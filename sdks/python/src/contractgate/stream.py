"""Incremental JSON parser and provider chunk adapters for streaming checks.

Pure: no I/O, no third-party imports. Character scanning only (no regex),
so untrusted model text cannot trigger polynomial backtracking.

The parser accepts text in any split. It finds the first top-level ``{``,
skipping leading prose and a markdown fence, and reports each top-level
field when its value is complete. Nested objects and arrays, string
escapes (including ``\\uXXXX`` surrogate pairs), and whitespace are
handled. Text after the closing ``}`` is ignored.

Accumulated text is capped at 1 MiB (the gateway request cap). Past the
cap the parser sets ``capped`` and stops reading further input. Callers
still forward every chunk.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from typing import Any, List, Optional

BYTE_CAP = 1_048_576


@dataclass
class ParsedField:
    """One top-level field whose value has closed."""

    key: str
    value: Any
    offset: int


class IncrementalJsonParser:
    """Feed chunks, read completed top-level fields."""

    def __init__(self) -> None:
        self.text = ""
        self.byte_len = 0
        self.capped = False
        self.complete = False
        self.fields: List[ParsedField] = []
        self._i = 0
        self._start = -1
        self._end = -1
        # lead: before the root object. body: inside it. trail: after it. dead: bad JSON.
        self._phase = "lead"
        self._stack: List[dict] = []
        self._scalar: Optional[str] = None  # string, number, literal
        self._reading_key = False
        self._buf: List[str] = []
        self._esc = 0  # 0 none, 1 backslash, 2 hex digits
        self._hex = ""
        self._high: Optional[int] = None

    def feed(self, chunk: str) -> List[ParsedField]:
        """Append ``chunk`` (subject to the byte cap) and return newly completed fields."""
        if not chunk:
            return []
        if not self.capped:
            encoded = chunk.encode("utf-8")
            room = BYTE_CAP - self.byte_len
            if room <= 0:
                self.capped = True
            elif len(encoded) > room:
                self.capped = True
                piece = _utf8_prefix(encoded, room)
                if piece:
                    self.text += piece
                    self.byte_len += len(piece.encode("utf-8"))
            else:
                self.text += chunk
                self.byte_len += len(encoded)
        before = len(self.fields)
        self._scan()
        return self.fields[before:]

    def json_slice(self) -> str:
        """The root object text, or "" when the object never opened."""
        if self._start < 0:
            return ""
        end = self._end if self._end >= 0 else len(self.text)
        return self.text[self._start:end]

    def partial_object(self) -> dict:
        """Complete object when the root closed, otherwise fields finished so far.

        An empty dict means nothing completed (abort mid-value, or no ``{``).
        """
        if self.complete:
            try:
                obj = json.loads(self.json_slice())
            except json.JSONDecodeError:
                obj = None
            if isinstance(obj, dict):
                return obj
        out: dict = {}
        for field in self.fields:
            out[field.key] = field.value
        return out

    def _scan(self) -> None:
        while self._i < len(self.text) and self._phase != "dead":
            if self._phase == "trail":
                self._i = len(self.text)
                return
            ch = self.text[self._i]
            if self._step(ch):
                self._i += 1

    def _step(self, ch: str) -> bool:
        if self._phase == "lead":
            if ch == "{":
                self._start = self._i
                self._stack.append({"kind": "object", "obj": {}, "expect": "key_or_end"})
                self._phase = "body"
            return True

        if self._scalar == "string":
            return self._step_string(ch)
        if self._scalar == "number":
            return self._step_number(ch)
        if self._scalar == "literal":
            return self._step_literal(ch)

        frame = self._stack[-1]
        if ch in " \t\r\n":
            return True

        expect = frame["expect"]
        if expect == "colon":
            if ch != ":":
                self._phase = "dead"
                return True
            frame["expect"] = "value"
            return True

        if expect == "comma_or_end":
            if ch == ",":
                frame["expect"] = "key_or_end" if frame["kind"] == "object" else "value"
                return True
            if ch == "}" and frame["kind"] == "object":
                return self._close_container()
            if ch == "]" and frame["kind"] == "array":
                return self._close_container()
            self._phase = "dead"
            return True

        if expect == "key_or_end":
            if ch == "}" and frame["kind"] == "object":
                return self._close_container()
            if ch == '"':
                self._begin_string(key=True)
                return True
            self._phase = "dead"
            return True

        # value
        if ch == '"':
            self._begin_string(key=False)
            return True
        if ch == "{":
            self._stack.append({"kind": "object", "obj": {}, "expect": "key_or_end"})
            return True
        if ch == "[":
            self._stack.append({"kind": "array", "obj": [], "expect": "value"})
            return True
        if ch == "]" and frame["kind"] == "array" and not frame["obj"]:
            return self._close_container()
        if ch in "-0123456789":
            self._scalar = "number"
            self._buf = [ch]
            return True
        if ch in "tfn":
            self._scalar = "literal"
            self._buf = [ch]
            return True
        self._phase = "dead"
        return True

    def _begin_string(self, *, key: bool) -> None:
        self._scalar = "string"
        self._reading_key = key
        self._buf = []
        self._esc = 0
        self._hex = ""
        self._high = None

    def _step_string(self, ch: str) -> bool:
        if self._esc == 1:
            self._esc = 0
            mapping = {'"': '"', "\\": "\\", "/": "/", "b": "\b", "f": "\f", "n": "\n", "r": "\r", "t": "\t"}
            if ch in mapping:
                self._emit_char(mapping[ch])
                return True
            if ch == "u":
                self._esc = 2
                self._hex = ""
                return True
            self._phase = "dead"
            self._scalar = None
            return True
        if self._esc == 2:
            if ch not in "0123456789abcdefABCDEF":
                self._phase = "dead"
                self._scalar = None
                return True
            self._hex += ch
            if len(self._hex) < 4:
                return True
            self._esc = 0
            code = int(self._hex, 16)
            self._hex = ""
            if self._high is not None:
                high = self._high
                self._high = None
                if 0xDC00 <= code <= 0xDFFF:
                    self._buf.append(chr(0x10000 + ((high - 0xD800) << 10) + (code - 0xDC00)))
                else:
                    self._buf.append(chr(high))
                    self._buf.append(chr(code))
                return True
            if 0xD800 <= code <= 0xDBFF:
                self._high = code
                return True
            self._buf.append(chr(code))
            return True
        if ch == "\\":
            self._esc = 1
            return True
        if ch == '"':
            if self._high is not None:
                self._buf.append(chr(self._high))
                self._high = None
            value = "".join(self._buf)
            self._scalar = None
            self._buf = []
            if self._reading_key:
                self._stack[-1]["key"] = value
                self._stack[-1]["expect"] = "colon"
                self._reading_key = False
            else:
                self._finish_value(value)
            return True
        if self._high is not None:
            self._buf.append(chr(self._high))
            self._high = None
        self._buf.append(ch)
        return True

    def _emit_char(self, ch: str) -> None:
        if self._high is not None:
            self._buf.append(chr(self._high))
            self._high = None
        self._buf.append(ch)

    def _step_number(self, ch: str) -> bool:
        if ch in "0123456789.+-eE":
            # A sign is only valid after e/E or as the first character (already stored).
            if ch in "+-" and (not self._buf or self._buf[-1] not in "eE"):
                return self._end_number()
            self._buf.append(ch)
            return True
        return self._end_number()

    def _end_number(self) -> bool:
        raw = "".join(self._buf)
        self._buf = []
        self._scalar = None
        try:
            if any(c in raw for c in ".eE"):
                value: Any = json.loads(raw)
            else:
                value = json.loads(raw)
        except json.JSONDecodeError:
            self._phase = "dead"
            return False
        self._finish_value(value, end=self._i)
        return False  # retry ch as a structural character

    def _step_literal(self, ch: str) -> bool:
        if ch.isalpha():
            self._buf.append(ch)
            return True
        word = "".join(self._buf)
        self._buf = []
        self._scalar = None
        values = {"true": True, "false": False, "null": None}
        if word not in values:
            self._phase = "dead"
            return False
        self._finish_value(values[word], end=self._i)
        return False

    def _finish_value(self, value: Any, end: Optional[int] = None) -> None:
        frame = self._stack[-1]
        if end is None:
            end = self._i + 1
        if frame["kind"] == "object":
            key = frame.get("key")
            frame["obj"][key] = value
            frame["expect"] = "comma_or_end"
            if len(self._stack) == 1 and isinstance(key, str):
                self.fields.append(ParsedField(key=key, value=value, offset=end))
        else:
            frame["obj"].append(value)
            frame["expect"] = "comma_or_end"

    def _close_container(self) -> bool:
        frame = self._stack.pop()
        obj = frame["obj"]
        if not self._stack:
            self.complete = True
            self._end = self._i + 1
            self._phase = "trail"
            return True
        self._finish_value(obj)
        return True


def _utf8_prefix(encoded: bytes, room: int) -> str:
    """Decode the longest prefix of ``encoded`` that fits in ``room`` bytes."""
    take = encoded[:room]
    while take and (take[-1] & 0xC0) == 0x80:
        take = take[:-1]
    # Drop a dangling leading byte of a multibyte sequence.
    if take and take[-1] >= 0x80:
        # continuation bytes already stripped; if this starts a sequence
        # that needed more bytes, drop it.
        b = take[-1]
        need = 1
        if b >= 0xF0:
            need = 4
        elif b >= 0xE0:
            need = 3
        elif b >= 0xC0:
            need = 2
        # Count how many bytes this last sequence occupies at the end.
        start = len(take) - 1
        while start > 0 and (take[start] & 0xC0) == 0x80:
            start -= 1
        if len(take) - start < need:
            take = take[:start]
    return take.decode("utf-8", errors="ignore")


def extract_text_delta(chunk: Any) -> str:
    """JSON text carried by one provider chunk. Unknown shapes yield ""."""
    if isinstance(chunk, str):
        return chunk
    if isinstance(chunk, (bytes, bytearray)):
        return bytes(chunk).decode("utf-8", errors="replace")

    event_type = _get(chunk, "type")
    if event_type == "content_block_delta":
        delta = _get(chunk, "delta")
        delta_type = _get(delta, "type")
        if delta_type == "text_delta":
            text = _get(delta, "text")
            return text if isinstance(text, str) else ""
        if delta_type == "input_json_delta":
            text = _get(delta, "partial_json")
            return text if isinstance(text, str) else ""
        return ""
    if isinstance(event_type, str) and event_type:
        # Other Anthropic events (message_start, content_block_stop, ping, ...).
        # Fall through only when the chunk also looks like an OpenAI choice.
        if _get(chunk, "choices") is None:
            return ""

    choices = _get(chunk, "choices")
    if isinstance(choices, list) and choices:
        delta = _get(choices[0], "delta")
        if delta is None:
            return ""
        tool_calls = _get(delta, "tool_calls")
        if isinstance(tool_calls, list) and tool_calls:
            fn = _get(tool_calls[0], "function")
            args = _get(fn, "arguments")
            if isinstance(args, str):
                return args
        content = _get(delta, "content")
        if isinstance(content, str):
            return content
    return ""


def _get(obj: Any, key: str) -> Any:
    if obj is None:
        return None
    if isinstance(obj, dict):
        return obj.get(key)
    if hasattr(obj, key):
        return getattr(obj, key)
    return None


def close_provider_stream(stream: Any) -> None:
    """Close a provider stream. Missing methods and errors are ignored."""
    if stream is None:
        return
    for name in ("close", "return"):
        fn = getattr(stream, name, None)
        if not callable(fn):
            continue
        try:
            result = fn()
        except Exception:
            continue
        # A sync close must not leave an un-awaited coroutine.
        close_coro = getattr(result, "close", None)
        if callable(close_coro) and hasattr(result, "__await__"):
            try:
                close_coro()
            except Exception:
                pass
    controller = getattr(stream, "controller", None)
    abort = getattr(controller, "abort", None) if controller is not None else None
    if callable(abort):
        try:
            abort()
        except Exception:
            pass


async def aclose_provider_stream(stream: Any) -> None:
    """Async close. Swallows errors from close, aclose, return, and abort."""
    if stream is None:
        return
    for name in ("aclose", "close", "return"):
        fn = getattr(stream, name, None)
        if not callable(fn):
            continue
        try:
            result = fn()
        except Exception:
            continue
        if hasattr(result, "__await__"):
            try:
                await result
            except Exception:
                pass
    controller = getattr(stream, "controller", None)
    abort = getattr(controller, "abort", None) if controller is not None else None
    if callable(abort):
        try:
            abort()
        except Exception:
            pass
