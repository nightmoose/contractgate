"""LLMGate — thin wrapper over existing egress validation for LLM outputs.

See `docs/rfcs/094-sdk-llm-output-guard.md`. All validation goes through
`client.egress(contract_id=..., events=[...])`; this module adds response-
shape extraction and a bounded auto-repair re-prompt loop. No engine code,
no new endpoint. The caller brings their own LLM client (OpenAI, Anthropic,
Ollama, vLLM) and binds it on the gate.

Public surface:
    LLMGate, AsyncLLMGate       sync + async wrapper classes
    LLMGateResult               dataclass returned by every call
    LLMResponseError            raised on unparseable / streamed responses
    extract_json                module-level extractor (also used internally)

Keep imports lazy — the submodule must be importable without pulling any
provider SDK.
"""

from __future__ import annotations

import json
import re
import warnings
from dataclasses import dataclass, field
from typing import Any, AsyncIterator, Awaitable, Callable, Dict, Iterator, List, Mapping, Optional, Tuple, Union

from contractgate.async_client import AsyncClient
from contractgate.client import Client
from contractgate.contract import Contract
from contractgate.exceptions import ContractGateError, ValidationFailedError
from contractgate.models import ContractResponse, EgressResponse, Violation, ViolationKind
from contractgate.stream import (
    IncrementalJsonParser,
    aclose_provider_stream,
    close_provider_stream,
    extract_text_delta,
)
from contractgate.validator import validate_completed_field
from contractgate.provenance import (
    ProvenanceCheck,
    ProvenanceFinding,
    coerce_config,
    provenance_hint,
    source_text_from_messages,
    unsupported_fields,
)

_UUID_RE = re.compile(
    r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$", re.IGNORECASE
)


def _is_uuid(value: str) -> bool:
    return bool(_UUID_RE.match(value))


def _match_contract(rows: List[ContractResponse], name: str) -> str:
    """Return the id of the contract named ``name``.

    The gateway's egress and ingest routes take a contract UUID, but the
    contract's YAML ``name`` is what people know, so a name is accepted and
    looked up once on the key's contract list.
    """
    match = next((r for r in rows if r.name == name), None) or next(
        (r for r in rows if r.name.lower() == name.lower()), None
    )
    if match is None:
        names = ", ".join(sorted(r.name for r in rows)) or "none"
        raise ContractGateError(
            f"No contract named {name!r} on this API key. Pass the contract's "
            f"UUID or one of these names: {names}."
        )
    return match.id

MAX_RETRIES_CAP = 5
_DEFAULT_MAX_RETRIES = 2
_FENCE = "```"


def _strip_fence(s: str) -> str:
    """Remove one outer ```` ```json ... ``` ```` fence from ``s`` (already stripped).

    Plain string checks instead of a regex: LLM output is untrusted, and the
    lazy-match regex this replaces backtracks polynomially on input like a
    fence followed by many spaces (CodeQL js/polynomial-redos).
    """
    if len(s) < 2 * len(_FENCE) or not (s.startswith(_FENCE) and s.endswith(_FENCE)):
        return s
    inner = s[len(_FENCE) : -len(_FENCE)]
    if inner[:4].lower() == "json":
        inner = inner[4:]
    return inner.strip()


class LLMResponseError(ContractGateError):
    """Raised when an LLM response cannot be parsed into a JSON object."""


@dataclass
class LLMGateResult:
    """Outcome of a validate / completion / message call.

    ``payload`` is the egress-sanitized object the caller should forward
    downstream — RFC-093 forbids forwarding the original response body
    after a ``block`` or ``fail`` disposition. On ``ok=False``, ``payload``
    is the sanitized form of what the gateway rejected.
    """

    ok: bool
    payload: Dict[str, Any]
    violations: List[Violation]
    attempts: int
    raw_response: Any
    repair_hints: List[str] = field(default_factory=list)
    provenance: List[ProvenanceFinding] = field(default_factory=list)
    # Streaming (RFC-123). Empty / false on the non-streaming path.
    early_violations: List[Violation] = field(default_factory=list)
    streamed: bool = False
    aborted: bool = False


class StreamingOptions(dict):
    """Options for a streaming check. ``on_violation`` is ``flag`` or ``abort``.

    ``flag`` (default) records an early violation and keeps reading.
    ``abort`` stops the provider stream. Text already yielded stays yielded.
    One egress call still runs at the end.
    """


@dataclass
class CompletedField:
    """A top-level field that closed in this chunk, with the early local check."""

    path: str
    value: Any
    ok: bool
    violations: List[Violation]


@dataclass
class StreamPart:
    """One provider chunk, plus any fields that closed inside it.

    ``result`` is set only on the last part. That part is the verdict.
    """

    chunk: Any
    text: str
    completed_fields: List[CompletedField]
    violations: List[Violation]
    aborted: bool
    done: bool
    result: Optional[LLMGateResult] = None


# ---------------------------------------------------------------------------
# Response-shape extraction
# ---------------------------------------------------------------------------


def extract_json(response: Any) -> Dict[str, Any]:
    """Pull a JSON object out of common LLM response shapes.

    Supports:
      - OpenAI ChatCompletion         ``choices[0].message.content`` (JSON mode)
      - OpenAI ChatCompletion         ``choices[0].message.tool_calls[0].function.arguments``
      - OpenAI Responses API          ``output_parsed`` (dict passthrough)
      - Anthropic Message             first ``content[*]`` with ``type == 'tool_use'`` → ``.input``
      - str                           parsed with markdown-fence tolerance
      - dict                          passthrough

    Streaming responses (iterators) raise ``LLMResponseError``.
    Unrecognizable shapes raise ``LLMResponseError``.
    """
    if _is_streaming(response):
        raise LLMResponseError(
            "streaming responses are not supported in v1 — pass stream=False "
            "or call validate_only(response) with a non-streaming response"
        )

    extracted = _try_openai_chat(response)
    if extracted is not None:
        return extracted

    extracted = _try_anthropic_message(response)
    if extracted is not None:
        return extracted

    extracted = _try_openai_responses(response)
    if extracted is not None:
        return extracted

    if isinstance(response, str):
        return _json_loads_fence_tolerant(response)

    if isinstance(response, dict):
        return response

    raise LLMResponseError(
        f"unrecognized response shape (type={type(response).__name__}); "
        "pass a dict, a JSON string, or a response from OpenAI / Anthropic"
    )


def _is_streaming(response: Any) -> bool:
    if isinstance(response, (dict, list, str, bytes)):
        return False
    # Non-stream responses expose one of these terminal attributes/keys.
    for name in ("choices", "content", "output_parsed"):
        if hasattr(response, name) or (isinstance(response, dict) and name in response):
            return False
    return hasattr(response, "__next__") or hasattr(response, "__aiter__")


def _get(obj: Any, key: str) -> Any:
    """Attribute-or-key lookup. Treats missing as ``None``."""
    if obj is None:
        return None
    if hasattr(obj, key):
        return getattr(obj, key)
    if isinstance(obj, dict):
        return obj.get(key)
    return None


def _try_openai_chat(response: Any) -> Optional[Dict[str, Any]]:
    choices = _get(response, "choices")
    if not choices:
        return None
    first = choices[0] if isinstance(choices, list) and choices else None
    if first is None:
        return None
    msg = _get(first, "message")
    if msg is None:
        return None

    # Tool call takes precedence over message content when both are present —
    # tool_calls carry structured args that are typically more trustworthy
    # than free-form JSON mode output.
    tool_calls = _get(msg, "tool_calls")
    if tool_calls:
        func = _get(tool_calls[0], "function")
        args = _get(func, "arguments")
        if isinstance(args, str):
            return _json_loads_fence_tolerant(args)
        if isinstance(args, dict):
            return args

    content = _get(msg, "content")
    if isinstance(content, str) and content.strip():
        return _json_loads_fence_tolerant(content)
    return None


def _try_anthropic_message(response: Any) -> Optional[Dict[str, Any]]:
    content = _get(response, "content")
    if not isinstance(content, list) or not content:
        return None
    for block in content:
        if _get(block, "type") == "tool_use":
            inp = _get(block, "input")
            if isinstance(inp, dict):
                return inp
    # Fallback: Anthropic can also return a text block with a JSON string.
    for block in content:
        if _get(block, "type") == "text":
            text = _get(block, "text")
            if isinstance(text, str) and text.strip():
                try:
                    return _json_loads_fence_tolerant(text)
                except LLMResponseError:
                    continue
    return None


def _try_openai_responses(response: Any) -> Optional[Dict[str, Any]]:
    out = _get(response, "output_parsed")
    if isinstance(out, dict):
        return out
    return None


def _json_loads_fence_tolerant(s: str) -> Dict[str, Any]:
    """``json.loads`` that strips an outer ```` ```json ... ``` ```` fence."""
    stripped = _strip_fence(s.strip())
    try:
        obj = json.loads(stripped)
    except json.JSONDecodeError as e:
        raise LLMResponseError(f"response is not valid JSON: {e}") from e
    if not isinstance(obj, dict):
        raise LLMResponseError(
            f"response JSON is not an object (got {type(obj).__name__})"
        )
    return obj


# ---------------------------------------------------------------------------
# Shared helpers
# ---------------------------------------------------------------------------


def _clamp_retries(n: int) -> int:
    if n < 0:
        return 0
    if n > MAX_RETRIES_CAP:
        warnings.warn(
            f"max_retries={n} exceeds hard cap {MAX_RETRIES_CAP}; clamping to {MAX_RETRIES_CAP}",
            stacklevel=3,
        )
        return MAX_RETRIES_CAP
    return n


def _default_repair_prompt(violations: List[Violation]) -> str:
    lines = [
        "The previous JSON was rejected by schema validation. Fix the "
        "violations below and return ONLY the corrected JSON object. No "
        "prose, no markdown fence.",
    ]
    for v in violations:
        lines.append(f"- field '{v.field}': {v.message}")
    return "\n".join(lines)


def _result_from_egress(
    egress: EgressResponse,
    *,
    raw_response: Any,
    attempts: int,
    hints: Optional[List[str]] = None,
) -> LLMGateResult:
    first_outcome = egress.outcomes[0] if egress.outcomes else None
    violations: List[Violation] = list(first_outcome.violations) if first_outcome else []
    payload_record: Dict[str, Any] = {}
    if egress.payload:
        first = egress.payload[0]
        if isinstance(first, dict):
            payload_record = first
    return LLMGateResult(
        ok=egress.failed == 0,
        payload=payload_record,
        violations=violations,
        attempts=attempts,
        raw_response=raw_response,
        repair_hints=list(hints) if hints else [],
    )


def _egress_from_rejection(err: ValidationFailedError) -> EgressResponse:
    """Turn a 422 egress rejection back into an ``EgressResponse``.

    The gateway answers 422 when every event in the batch fails, which is
    always the case for a gate's single-event batch. The body is still a full
    egress response with per-field violations, so a failed validation is a
    result (``ok=False``), not an exception. Any other 422 (e.g. a deprecated
    version pin) has no ``outcomes`` and is re-raised.
    """
    body = err.body
    if isinstance(body, dict) and "outcomes" in body and "failed" in body:
        return EgressResponse.from_dict(body)
    raise err


def _require_llm(llm: Any) -> None:
    """``llm`` is only needed to call a provider; ``validate_only`` works without it."""
    if llm is None:
        raise ValueError(
            "completion() and message() need an `llm` client (OpenAI / Anthropic / "
            "Ollama / vLLM). Example: LLMGate(..., llm=OpenAI()). "
            "validate_only() works without one."
        )


def _append_user_message(messages: List[Dict[str, Any]], hint: str) -> List[Dict[str, Any]]:
    """Add a repair hint as user text while keeping user/assistant turns alternating.

    If the conversation already ends with a user turn, the hint is folded into
    that turn (string content gets a blank line and the hint; a list of content
    parts gets an extra text part). Two consecutive user messages are rejected
    by some chat templates (Gemma: "Conversation roles must alternate").
    Otherwise the hint becomes a new user message. The caller's list and dicts
    are never mutated.
    """
    out = list(messages)
    if out and isinstance(out[-1], dict) and out[-1].get("role") == "user":
        content = out[-1].get("content")
        if isinstance(content, str):
            out[-1] = {**out[-1], "content": f"{content}\n\n{hint}" if content else hint}
            return out
        if isinstance(content, list):
            out[-1] = {**out[-1], "content": list(content) + [{"type": "text", "text": hint}]}
            return out
    out.append({"role": "user", "content": hint})
    return out


def _cleared_candidates(
    payload: Dict[str, Any], found: List[Tuple[str, Any]]
) -> List[Tuple[str, Dict[str, Any]]]:
    """Payloads to try, in order, with the unsupported values cleared.

    First the fields set to ``null``; then, for contracts that reject an
    explicit ``null`` on an optional field, the fields left out. Whichever
    the contract accepts is kept; if neither passes, the attempt fails.
    """
    names = {name for name, _value in found}
    nulled = {k: (None if k in names else v) for k, v in payload.items()}
    removed = {k: v for k, v in payload.items() if k not in names}
    return [("nulled", nulled), ("removed", removed)]


def _provenance_failure(
    last: LLMGateResult,
    found: List[Tuple[str, Any]],
    findings: List[ProvenanceFinding],
) -> LLMGateResult:
    extra = [
        Violation(
            field=name,
            message=(
                f"Field '{name}' holds a value that does not appear in the source text "
                "(provenance check); it was not passed through."
            ),
            kind=ViolationKind.PROVENANCE_VIOLATION,
        )
        for name, _value in found
    ]
    return LLMGateResult(
        ok=False,
        payload=last.payload,
        violations=list(last.violations) + extra,
        attempts=last.attempts,
        raw_response=last.raw_response,
        repair_hints=list(last.repair_hints),
        provenance=list(findings),
    )


def _provenance_applies(config: ProvenanceCheck, attempt: int) -> bool:
    return config.enabled and (config.scope == "all" or attempt > 1)


def _stream_mode(streaming: Optional[Mapping[str, Any]]) -> str:
    if streaming is None:
        return "flag"
    if not isinstance(streaming, dict):
        raise LLMResponseError(
            "streaming must be a dict with on_violation set to 'flag' or 'abort'"
        )
    mode = streaming.get("on_violation", "flag")
    if mode not in ("flag", "abort"):
        raise LLMResponseError("streaming on_violation must be 'flag' or 'abort'")
    return str(mode)


def _reject_stream_repair(auto_repair: bool) -> None:
    if auto_repair:
        raise LLMResponseError(
            "auto_repair is not supported with streaming yet. "
            "Run the stream without auto_repair. The final egress result is the verdict."
        )


def _annotate_fields(compiled: Any, parsed: List[Any]) -> Tuple[List[CompletedField], List[Violation]]:
    completed: List[CompletedField] = []
    violations: List[Violation] = []
    for field in parsed:
        if compiled is None:
            completed.append(CompletedField(field.key, field.value, True, []))
            continue
        found = validate_completed_field(compiled, field.key, field.value)
        completed.append(CompletedField(field.key, field.value, not found, found))
        violations.extend(found)
    return completed, violations


async def _aprovenance_on_attempt(gate: Any, result: LLMGateResult, egress: EgressResponse, payload: Dict[str, Any], source: str, raw: Any) -> LLMGateResult:
    """Async twin of :func:`_provenance_on_attempt`."""
    if not (egress.failed == 0 and _provenance_applies(gate._provenance, 1)):
        return result
    found = unsupported_fields(payload, source, gate._provenance)
    if not found:
        return result
    if gate._provenance.on_unsupported == "null":
        for action, candidate in _cleared_candidates(payload, found):
            cleared = await gate._egress(candidate)
            if cleared.failed == 0:
                findings = [ProvenanceFinding(n, v, action, 1) for n, v in found]
                kept = _result_from_egress(cleared, raw_response=raw, attempts=1)
                kept.provenance = findings
                return kept
    findings = [ProvenanceFinding(n, v, "failed", 1) for n, v in found]
    return _provenance_failure(result, found, findings)


def _provenance_on_attempt(gate: Any, result: LLMGateResult, egress: EgressResponse, payload: Dict[str, Any], source: str, raw: Any) -> LLMGateResult:
    """Provenance for attempt 1, the same rules as the non-stream loop."""
    if not (egress.failed == 0 and _provenance_applies(gate._provenance, 1)):
        return result
    found = unsupported_fields(payload, source, gate._provenance)
    if not found:
        return result
    if gate._provenance.on_unsupported == "null":
        for action, candidate in _cleared_candidates(payload, found):
            cleared = gate._egress(candidate)
            if cleared.failed == 0:
                findings = [ProvenanceFinding(n, v, action, 1) for n, v in found]
                kept = _result_from_egress(cleared, raw_response=raw, attempts=1)
                kept.provenance = findings
                return kept
    findings = [ProvenanceFinding(n, v, "failed", 1) for n, v in found]
    return _provenance_failure(result, found, findings)


# ---------------------------------------------------------------------------
# Sync gate
# ---------------------------------------------------------------------------


class LLMGate:
    """Validate LLM structured output against a deployed contract.

    Construct once per contract, call ``completion`` / ``message`` /
    ``validate_only``. The underlying ``Client`` is owned by this gate
    unless an existing client is injected via ``client=...`` (useful for
    tests + for sharing a connection pool across multiple gates).
    """

    def __init__(
        self,
        *,
        api_key: str,
        contract_id: str,
        llm: Any = None,
        base_url: str = "https://api.datacontractgate.com",
        version: Optional[str] = None,
        disposition: Optional[str] = None,
        on_fail: Optional[str] = None,
        max_retries: int = _DEFAULT_MAX_RETRIES,
        repair_prompt: Optional[Callable[[List[Violation]], str]] = None,
        client: Optional[Client] = None,
        provenance: Union[bool, ProvenanceCheck, None] = True,
    ) -> None:
        self._llm = llm
        self._contract_id = contract_id
        self._resolved: Dict[str, str] = {}
        self._version = version
        self._disposition = disposition
        self._on_fail = on_fail
        self._max_retries = _clamp_retries(max_retries)
        self._repair_prompt = repair_prompt or _default_repair_prompt
        self._provenance = coerce_config(provenance)
        if client is None:
            self._client = Client(base_url=base_url, api_key=api_key)
            self._owns_client = True
        else:
            self._client = client
            self._owns_client = False

    # ---- lifecycle -------------------------------------------------------

    def close(self) -> None:
        if self._owns_client:
            self._client.close()

    def __enter__(self) -> "LLMGate":
        return self

    def __exit__(self, exc_type, exc, tb) -> None:
        self.close()

    # ---- public API ------------------------------------------------------

    def completion(
        self,
        *,
        model: str,
        messages: List[Dict[str, Any]],
        auto_repair: bool = False,
        source_text: Optional[str] = None,
        stream: bool = False,
        streaming: Optional[Mapping[str, Any]] = None,
        **provider_kwargs: Any,
    ) -> Union[LLMGateResult, Iterator[StreamPart]]:
        """OpenAI-protocol wrapper. Calls ``llm.chat.completions.create``.

        Works unchanged for vLLM and OpenAI-compatible Ollama endpoints.

        ``stream=True`` without ``streaming`` raises ``LLMResponseError``,
        the same as before. Pass ``streaming={"on_violation": "flag"}``
        (or ``"abort"``) to stream. ``streaming`` without ``stream=True``
        also raises. ``auto_repair`` is not supported on a stream.
        """
        if streaming is not None and not stream:
            raise LLMResponseError(
                "streaming requires stream=True. Pass both, or call "
                "gate.stream() with a stream you already opened."
            )
        if stream and streaming is None:
            self._reject_stream_kwarg({"stream": True})
        if stream:
            _require_llm(self._llm)
            _reject_stream_repair(auto_repair)
            mode = _stream_mode(streaming)
            provider_kwargs = dict(provider_kwargs)
            provider_kwargs["stream"] = True
            provider_stream = self._llm.chat.completions.create(
                model=model, messages=messages, **provider_kwargs
            )
            return self._iter_stream(
                provider_stream, mode, messages=messages, source_text=source_text
            )
        self._reject_stream_kwarg(provider_kwargs)
        _require_llm(self._llm)

        def call(current: List[Dict[str, Any]]) -> Any:
            return self._llm.chat.completions.create(
                model=model, messages=current, **provider_kwargs
            )

        return self._run_loop(messages, call, auto_repair=auto_repair, source_text=source_text)

    def message(
        self,
        *,
        model: str,
        messages: List[Dict[str, Any]],
        max_tokens: int = 1024,
        auto_repair: bool = False,
        source_text: Optional[str] = None,
        stream: bool = False,
        streaming: Optional[Mapping[str, Any]] = None,
        **provider_kwargs: Any,
    ) -> Union[LLMGateResult, Iterator[StreamPart]]:
        """Anthropic-protocol wrapper. Calls ``llm.messages.create``.

        Streaming rules match :meth:`completion`.
        """
        if streaming is not None and not stream:
            raise LLMResponseError(
                "streaming requires stream=True. Pass both, or call "
                "gate.stream() with a stream you already opened."
            )
        if stream and streaming is None:
            self._reject_stream_kwarg({"stream": True})
        if stream:
            _require_llm(self._llm)
            _reject_stream_repair(auto_repair)
            mode = _stream_mode(streaming)
            provider_kwargs = dict(provider_kwargs)
            provider_kwargs["stream"] = True
            provider_stream = self._llm.messages.create(
                model=model,
                messages=messages,
                max_tokens=max_tokens,
                **provider_kwargs,
            )
            return self._iter_stream(
                provider_stream, mode, messages=messages, source_text=source_text
            )
        self._reject_stream_kwarg(provider_kwargs)
        _require_llm(self._llm)

        def call(current: List[Dict[str, Any]]) -> Any:
            return self._llm.messages.create(
                model=model,
                messages=current,
                max_tokens=max_tokens,
                **provider_kwargs,
            )

        return self._run_loop(messages, call, auto_repair=auto_repair, source_text=source_text)

    def stream(
        self,
        provider_stream: Any,
        streaming: Optional[Mapping[str, Any]] = None,
    ) -> Iterator[StreamPart]:
        """Wrap a provider stream the caller already opened.

        ``streaming`` defaults to ``{"on_violation": "flag"}``.
        """
        return self._iter_stream(
            provider_stream, _stream_mode(streaming), messages=None, source_text=None
        )

    def _load_stream_contract(self):
        """Fetch and compile once per gate. A fetch failure disables early checks."""
        if getattr(self, "_stream_ready", False):
            return self._stream_compiled
        self._stream_ready = True
        self._stream_compiled = None
        try:
            cid = self._resolve(self._contract_id)
            if self._version:
                ver = self._client.get_version(cid, self._version)
            else:
                ver = self._client.get_latest_stable(cid)
            self._stream_compiled = Contract.from_yaml(ver.yaml_content).compile()
        except Exception:
            warnings.warn(
                "Could not load the contract for early stream checks. "
                "Streaming continues and the final egress call is the verdict.",
                UserWarning,
                stacklevel=3,
            )
        return self._stream_compiled

    def _iter_stream(
        self,
        provider_stream: Any,
        mode: str,
        *,
        messages: Optional[List[Dict[str, Any]]],
        source_text: Optional[str],
    ) -> Iterator[StreamPart]:
        parser = IncrementalJsonParser()
        compiled = self._load_stream_contract()
        early: List[Violation] = []
        iterator = iter(provider_stream)
        try:
            while True:
                try:
                    chunk = next(iterator)
                except StopIteration:
                    break
                text = extract_text_delta(chunk)
                parsed = parser.feed(text)
                completed, viol = _annotate_fields(compiled, parsed)
                early.extend(viol)
                if viol and mode == "abort":
                    close_provider_stream(iterator)
                    if iterator is not provider_stream:
                        close_provider_stream(provider_stream)
                    result = self._finalize_stream(
                        parser, early, True, messages, source_text, chunk
                    )
                    yield StreamPart(chunk, text, completed, viol, True, True, result)
                    return
                yield StreamPart(chunk, text, completed, viol, False, False, None)
        finally:
            close_provider_stream(iterator)
            if iterator is not provider_stream:
                close_provider_stream(provider_stream)
        result = self._finalize_stream(parser, early, False, messages, source_text, None)
        yield StreamPart(None, "", [], [], False, True, result)

    def _finalize_stream(
        self,
        parser: IncrementalJsonParser,
        early: List[Violation],
        aborted: bool,
        messages: Optional[List[Dict[str, Any]]],
        source_text: Optional[str],
        raw: Any,
    ) -> LLMGateResult:
        payload = parser.partial_object()
        egress = self._egress(payload)
        result = _result_from_egress(egress, raw_response=raw, attempts=1)
        if messages is not None or source_text is not None:
            source = source_text if source_text is not None else source_text_from_messages(messages or [])
            result = _provenance_on_attempt(self, result, egress, payload, source, raw)
        result.early_violations = list(early)
        result.streamed = True
        result.aborted = aborted
        return result

    def _resolve(self, contract_id: str) -> str:
        if _is_uuid(contract_id):
            return contract_id
        if contract_id not in self._resolved:
            self._resolved[contract_id] = _match_contract(
                self._client.list_contracts(), contract_id
            )
        return self._resolved[contract_id]

    def _egress(self, payload: Dict[str, Any], *, dry_run: bool = False) -> EgressResponse:
        try:
            return self._client.egress(
                contract_id=self._resolve(self._contract_id),
                events=[payload],
                version=self._version,
                disposition=self._disposition,
                dry_run=dry_run,
                on_fail=self._on_fail,
            )
        except ValidationFailedError as err:
            return _egress_from_rejection(err)

    def validate_only(
        self,
        response: Any,
        *,
        dry_run: bool = False,
    ) -> LLMGateResult:
        """Validate a response the caller already produced."""
        payload = extract_json(response)
        egress = self._egress(payload, dry_run=dry_run)
        return _result_from_egress(egress, raw_response=response, attempts=1)

    def mask_prompt(
        self,
        payload: Dict[str, Any],
        *,
        prompt_contract_id: str,
    ) -> Dict[str, Any]:
        """Return a prompt payload with RFC-004 transforms applied.

        One-line convenience over ``client.ingest(dry_run=True)``. The caller
        formats their prompt string from the returned dict.
        """
        resp = self._client.ingest(
            contract_id=self._resolve(prompt_contract_id),
            events=[payload],
            dry_run=True,
        )
        if resp.results and isinstance(resp.results[0].transformed_event, dict):
            return resp.results[0].transformed_event
        return payload

    # ---- internals -------------------------------------------------------

    @staticmethod
    def _reject_stream_kwarg(kwargs: Dict[str, Any]) -> None:
        if kwargs.pop("stream", False):
            raise LLMResponseError(
                "streaming responses are not supported in v1 — pass stream=False"
            )

    def _run_loop(
        self,
        messages: List[Dict[str, Any]],
        call: Callable[[List[Dict[str, Any]]], Any],
        *,
        auto_repair: bool,
        source_text: Optional[str] = None,
    ) -> LLMGateResult:
        current = list(messages)
        hints: List[str] = []
        source = source_text if source_text is not None else source_text_from_messages(messages)
        findings: List[ProvenanceFinding] = []
        last: Optional[LLMGateResult] = None
        total_attempts = self._max_retries + 1 if auto_repair else 1
        for attempt in range(1, total_attempts + 1):
            resp = call(current)
            try:
                payload = extract_json(resp)
            except LLMResponseError:
                if not auto_repair or attempt >= total_attempts:
                    raise
                hint = (
                    "The previous response was not valid JSON. Return ONLY a "
                    "JSON object matching the required schema. No prose, no "
                    "markdown fence."
                )
                hints.append(hint)
                current = _append_user_message(current, hint)
                continue
            egress = self._egress(payload)
            last = _result_from_egress(egress, raw_response=resp, attempts=attempt, hints=hints)
            if egress.failed == 0 and _provenance_applies(self._provenance, attempt):
                found = unsupported_fields(payload, source, self._provenance)
                if found:
                    if self._provenance.on_unsupported == "null":
                        for action, candidate in _cleared_candidates(payload, found):
                            cleared = self._egress(candidate)
                            if cleared.failed == 0:
                                findings += [
                                    ProvenanceFinding(n, v, action, attempt) for n, v in found
                                ]
                                kept = _result_from_egress(
                                    cleared, raw_response=resp, attempts=attempt, hints=hints
                                )
                                kept.provenance = list(findings)
                                return kept
                    findings += [ProvenanceFinding(n, v, "failed", attempt) for n, v in found]
                    last = _provenance_failure(last, found, findings)
                    if not auto_repair or attempt >= total_attempts:
                        return last
                    hint = provenance_hint(found)
                    hints.append(hint)
                    current = _append_user_message(current, hint)
                    continue
            last.provenance = list(findings)
            if egress.failed == 0 or not auto_repair or attempt >= total_attempts:
                return last
            hint = self._repair_prompt(last.violations)
            hints.append(hint)
            current = _append_user_message(current, hint)
        assert last is not None  # unreachable: the loop always sets ``last`` before exiting
        return last


# ---------------------------------------------------------------------------
# Async gate
# ---------------------------------------------------------------------------


class AsyncLLMGate:
    """Async mirror of :class:`LLMGate`. Same arguments, every call awaitable."""

    def __init__(
        self,
        *,
        api_key: str,
        contract_id: str,
        llm: Any = None,
        base_url: str = "https://api.datacontractgate.com",
        version: Optional[str] = None,
        disposition: Optional[str] = None,
        on_fail: Optional[str] = None,
        max_retries: int = _DEFAULT_MAX_RETRIES,
        repair_prompt: Optional[Callable[[List[Violation]], str]] = None,
        client: Optional[AsyncClient] = None,
        provenance: Union[bool, ProvenanceCheck, None] = True,
    ) -> None:
        self._llm = llm
        self._contract_id = contract_id
        self._resolved: Dict[str, str] = {}
        self._version = version
        self._disposition = disposition
        self._on_fail = on_fail
        self._max_retries = _clamp_retries(max_retries)
        self._repair_prompt = repair_prompt or _default_repair_prompt
        self._provenance = coerce_config(provenance)
        if client is None:
            self._client = AsyncClient(base_url=base_url, api_key=api_key)
            self._owns_client = True
        else:
            self._client = client
            self._owns_client = False

    async def aclose(self) -> None:
        if self._owns_client:
            await self._client.aclose()

    async def __aenter__(self) -> "AsyncLLMGate":
        return self

    async def __aexit__(self, exc_type, exc, tb) -> None:
        await self.aclose()

    def completion(
        self,
        *,
        model: str,
        messages: List[Dict[str, Any]],
        auto_repair: bool = False,
        source_text: Optional[str] = None,
        stream: bool = False,
        streaming: Optional[Mapping[str, Any]] = None,
        **provider_kwargs: Any,
    ) -> Union[Awaitable[LLMGateResult], AsyncIterator[StreamPart]]:
        """Async OpenAI wrapper. ``await`` the result, or ``async for`` a stream.

        Streaming rules match :meth:`LLMGate.completion`. ``stream=True``
        without ``streaming`` still raises ``LLMResponseError``.
        """
        if streaming is not None and not stream:
            raise LLMResponseError(
                "streaming requires stream=True. Pass both, or call "
                "gate.stream() with a stream you already opened."
            )
        if stream and streaming is None:
            LLMGate._reject_stream_kwarg({"stream": True})
        if stream:
            _require_llm(self._llm)
            _reject_stream_repair(auto_repair)
            return self._stream_completion(
                model=model,
                messages=messages,
                source_text=source_text,
                streaming=streaming,
                provider_kwargs=provider_kwargs,
            )
        return self._completion_call(
            model=model,
            messages=messages,
            auto_repair=auto_repair,
            source_text=source_text,
            provider_kwargs=provider_kwargs,
        )

    async def _completion_call(
        self,
        *,
        model: str,
        messages: List[Dict[str, Any]],
        auto_repair: bool,
        source_text: Optional[str],
        provider_kwargs: Dict[str, Any],
    ) -> LLMGateResult:
        LLMGate._reject_stream_kwarg(provider_kwargs)
        _require_llm(self._llm)

        async def call(current: List[Dict[str, Any]]) -> Any:
            return await self._llm.chat.completions.create(
                model=model, messages=current, **provider_kwargs
            )

        return await self._run_loop(
            messages, call, auto_repair=auto_repair, source_text=source_text
        )

    async def _stream_completion(
        self,
        *,
        model: str,
        messages: List[Dict[str, Any]],
        source_text: Optional[str],
        streaming: Optional[Mapping[str, Any]],
        provider_kwargs: Dict[str, Any],
    ) -> AsyncIterator[StreamPart]:
        mode = _stream_mode(streaming)
        kwargs = dict(provider_kwargs)
        kwargs["stream"] = True
        provider_stream = await self._llm.chat.completions.create(
            model=model, messages=messages, **kwargs
        )
        async for part in self._aiter_stream(
            provider_stream, mode, messages=messages, source_text=source_text
        ):
            yield part

    def message(
        self,
        *,
        model: str,
        messages: List[Dict[str, Any]],
        max_tokens: int = 1024,
        auto_repair: bool = False,
        source_text: Optional[str] = None,
        stream: bool = False,
        streaming: Optional[Mapping[str, Any]] = None,
        **provider_kwargs: Any,
    ) -> Union[Awaitable[LLMGateResult], AsyncIterator[StreamPart]]:
        """Async Anthropic wrapper. Streaming rules match :meth:`completion`."""
        if streaming is not None and not stream:
            raise LLMResponseError(
                "streaming requires stream=True. Pass both, or call "
                "gate.stream() with a stream you already opened."
            )
        if stream and streaming is None:
            LLMGate._reject_stream_kwarg({"stream": True})
        if stream:
            _require_llm(self._llm)
            _reject_stream_repair(auto_repair)
            return self._stream_message(
                model=model,
                messages=messages,
                max_tokens=max_tokens,
                source_text=source_text,
                streaming=streaming,
                provider_kwargs=provider_kwargs,
            )
        return self._message_call(
            model=model,
            messages=messages,
            max_tokens=max_tokens,
            auto_repair=auto_repair,
            source_text=source_text,
            provider_kwargs=provider_kwargs,
        )

    async def _message_call(
        self,
        *,
        model: str,
        messages: List[Dict[str, Any]],
        max_tokens: int,
        auto_repair: bool,
        source_text: Optional[str],
        provider_kwargs: Dict[str, Any],
    ) -> LLMGateResult:
        LLMGate._reject_stream_kwarg(provider_kwargs)
        _require_llm(self._llm)

        async def call(current: List[Dict[str, Any]]) -> Any:
            return await self._llm.messages.create(
                model=model,
                messages=current,
                max_tokens=max_tokens,
                **provider_kwargs,
            )

        return await self._run_loop(
            messages, call, auto_repair=auto_repair, source_text=source_text
        )

    async def _stream_message(
        self,
        *,
        model: str,
        messages: List[Dict[str, Any]],
        max_tokens: int,
        source_text: Optional[str],
        streaming: Optional[Mapping[str, Any]],
        provider_kwargs: Dict[str, Any],
    ) -> AsyncIterator[StreamPart]:
        mode = _stream_mode(streaming)
        kwargs = dict(provider_kwargs)
        kwargs["stream"] = True
        provider_stream = await self._llm.messages.create(
            model=model,
            messages=messages,
            max_tokens=max_tokens,
            **kwargs,
        )
        async for part in self._aiter_stream(
            provider_stream, mode, messages=messages, source_text=source_text
        ):
            yield part

    def stream(
        self,
        provider_stream: Any,
        streaming: Optional[Mapping[str, Any]] = None,
    ) -> AsyncIterator[StreamPart]:
        """Wrap an async iterable the caller already opened. Default policy is flag."""
        return self._aiter_stream(
            provider_stream, _stream_mode(streaming), messages=None, source_text=None
        )

    async def _load_stream_contract(self):
        if getattr(self, "_stream_ready", False):
            return self._stream_compiled
        self._stream_ready = True
        self._stream_compiled = None
        try:
            cid = await self._resolve(self._contract_id)
            if self._version:
                ver = await self._client.get_version(cid, self._version)
            else:
                ver = await self._client.get_latest_stable(cid)
            self._stream_compiled = Contract.from_yaml(ver.yaml_content).compile()
        except Exception:
            warnings.warn(
                "Could not load the contract for early stream checks. "
                "Streaming continues and the final egress call is the verdict.",
                UserWarning,
                stacklevel=3,
            )
        return self._stream_compiled

    async def _aiter_stream(
        self,
        provider_stream: Any,
        mode: str,
        *,
        messages: Optional[List[Dict[str, Any]]],
        source_text: Optional[str],
    ) -> AsyncIterator[StreamPart]:
        parser = IncrementalJsonParser()
        compiled = await self._load_stream_contract()
        early: List[Violation] = []
        iterator = provider_stream.__aiter__()
        try:
            while True:
                try:
                    chunk = await iterator.__anext__()
                except StopAsyncIteration:
                    break
                text = extract_text_delta(chunk)
                parsed = parser.feed(text)
                completed, viol = _annotate_fields(compiled, parsed)
                early.extend(viol)
                if viol and mode == "abort":
                    await aclose_provider_stream(iterator)
                    if iterator is not provider_stream:
                        await aclose_provider_stream(provider_stream)
                    result = await self._afinalize_stream(
                        parser, early, True, messages, source_text, chunk
                    )
                    yield StreamPart(chunk, text, completed, viol, True, True, result)
                    return
                yield StreamPart(chunk, text, completed, viol, False, False, None)
        finally:
            await aclose_provider_stream(iterator)
            if iterator is not provider_stream:
                await aclose_provider_stream(provider_stream)
        result = await self._afinalize_stream(parser, early, False, messages, source_text, None)
        yield StreamPart(None, "", [], [], False, True, result)

    async def _afinalize_stream(
        self,
        parser: IncrementalJsonParser,
        early: List[Violation],
        aborted: bool,
        messages: Optional[List[Dict[str, Any]]],
        source_text: Optional[str],
        raw: Any,
    ) -> LLMGateResult:
        payload = parser.partial_object()
        egress = await self._egress(payload)
        result = _result_from_egress(egress, raw_response=raw, attempts=1)
        if messages is not None or source_text is not None:
            source = source_text if source_text is not None else source_text_from_messages(messages or [])
            result = await _aprovenance_on_attempt(self, result, egress, payload, source, raw)
        result.early_violations = list(early)
        result.streamed = True
        result.aborted = aborted
        return result

    async def _resolve(self, contract_id: str) -> str:
        if _is_uuid(contract_id):
            return contract_id
        if contract_id not in self._resolved:
            self._resolved[contract_id] = _match_contract(
                await self._client.list_contracts(), contract_id
            )
        return self._resolved[contract_id]

    async def _egress(self, payload: Dict[str, Any], *, dry_run: bool = False) -> EgressResponse:
        try:
            return await self._client.egress(
                contract_id=await self._resolve(self._contract_id),
                events=[payload],
                version=self._version,
                disposition=self._disposition,
                dry_run=dry_run,
                on_fail=self._on_fail,
            )
        except ValidationFailedError as err:
            return _egress_from_rejection(err)

    async def validate_only(
        self,
        response: Any,
        *,
        dry_run: bool = False,
    ) -> LLMGateResult:
        payload = extract_json(response)
        egress = await self._egress(payload, dry_run=dry_run)
        return _result_from_egress(egress, raw_response=response, attempts=1)

    async def mask_prompt(
        self,
        payload: Dict[str, Any],
        *,
        prompt_contract_id: str,
    ) -> Dict[str, Any]:
        resp = await self._client.ingest(
            contract_id=await self._resolve(prompt_contract_id),
            events=[payload],
            dry_run=True,
        )
        if resp.results and isinstance(resp.results[0].transformed_event, dict):
            return resp.results[0].transformed_event
        return payload

    async def _run_loop(
        self,
        messages: List[Dict[str, Any]],
        call: Callable[[List[Dict[str, Any]]], Awaitable[Any]],
        *,
        auto_repair: bool,
        source_text: Optional[str] = None,
    ) -> LLMGateResult:
        current = list(messages)
        hints: List[str] = []
        source = source_text if source_text is not None else source_text_from_messages(messages)
        findings: List[ProvenanceFinding] = []
        last: Optional[LLMGateResult] = None
        total_attempts = self._max_retries + 1 if auto_repair else 1
        for attempt in range(1, total_attempts + 1):
            resp = await call(current)
            try:
                payload = extract_json(resp)
            except LLMResponseError:
                if not auto_repair or attempt >= total_attempts:
                    raise
                hint = (
                    "The previous response was not valid JSON. Return ONLY a "
                    "JSON object matching the required schema. No prose, no "
                    "markdown fence."
                )
                hints.append(hint)
                current = _append_user_message(current, hint)
                continue
            egress = await self._egress(payload)
            last = _result_from_egress(egress, raw_response=resp, attempts=attempt, hints=hints)
            if egress.failed == 0 and _provenance_applies(self._provenance, attempt):
                found = unsupported_fields(payload, source, self._provenance)
                if found:
                    if self._provenance.on_unsupported == "null":
                        for action, candidate in _cleared_candidates(payload, found):
                            cleared = await self._egress(candidate)
                            if cleared.failed == 0:
                                findings += [
                                    ProvenanceFinding(n, v, action, attempt) for n, v in found
                                ]
                                kept = _result_from_egress(
                                    cleared, raw_response=resp, attempts=attempt, hints=hints
                                )
                                kept.provenance = list(findings)
                                return kept
                    findings += [ProvenanceFinding(n, v, "failed", attempt) for n, v in found]
                    last = _provenance_failure(last, found, findings)
                    if not auto_repair or attempt >= total_attempts:
                        return last
                    hint = provenance_hint(found)
                    hints.append(hint)
                    current = _append_user_message(current, hint)
                    continue
            last.provenance = list(findings)
            if egress.failed == 0 or not auto_repair or attempt >= total_attempts:
                return last
            hint = self._repair_prompt(last.violations)
            hints.append(hint)
            current = _append_user_message(current, hint)
        assert last is not None
        return last


__all__ = [
    "LLMGate",
    "AsyncLLMGate",
    "LLMGateResult",
    "LLMResponseError",
    "StreamPart",
    "CompletedField",
    "StreamingOptions",
    "extract_json",
    "MAX_RETRIES_CAP",
    "ProvenanceCheck",
    "ProvenanceFinding",
]
