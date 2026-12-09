"""LLMGate streaming: flag, abort, one egress call, async, fetch failure."""

from __future__ import annotations

import json
from typing import Any, Dict, List

import httpx
import pytest

from contractgate import AsyncClient, Client
from contractgate.llm import AsyncLLMGate, LLMGate, LLMResponseError

CID = "11111111-1111-4111-8111-111111111111"
YAML = """
version: "1.0"
name: invoice_output
ontology:
  entities:
    - name: invoice_id
      type: string
      pattern: "^INV-"
    - name: total
      type: float
      min: 0
    - name: currency
      type: string
      enum: [USD, EUR]
"""


def _version_body() -> Dict[str, Any]:
    return {
        "id": "ver",
        "contract_id": CID,
        "version": "1.0",
        "state": "stable",
        "yaml_content": YAML,
        "created_at": "2026-01-01T00:00:00Z",
        "promoted_at": "2026-01-01T00:00:00Z",
        "deprecated_at": None,
        "compliance_mode": False,
    }


def _ok(payload: Dict[str, Any]) -> Dict[str, Any]:
    return {
        "total": 1,
        "passed": 1,
        "failed": 0,
        "dry_run": False,
        "disposition": "block",
        "resolved_version": "1.0",
        "payload": [payload],
        "outcomes": [
            {
                "index": 0,
                "passed": True,
                "violations": [],
                "validation_us": 1,
                "action": "included",
            }
        ],
    }


class _Chunks:
    def __init__(self, chunks: List[Any]) -> None:
        self.chunks = list(chunks)
        self.i = 0
        self.closed = False
        self.pulled = 0

    def __iter__(self):
        return self

    def __next__(self):
        if self.closed or self.i >= len(self.chunks):
            raise StopIteration
        self.pulled += 1
        chunk = self.chunks[self.i]
        self.i += 1
        return chunk

    def close(self) -> None:
        self.closed = True


class _AsyncChunks:
    def __init__(self, chunks: List[Any]) -> None:
        self.chunks = list(chunks)
        self.i = 0
        self.closed = False
        self.pulled = 0

    def __aiter__(self):
        return self

    async def __anext__(self):
        if self.closed or self.i >= len(self.chunks):
            raise StopAsyncIteration
        self.pulled += 1
        chunk = self.chunks[self.i]
        self.i += 1
        return chunk

    async def aclose(self) -> None:
        self.closed = True


def _client(calls: List[Any], *, fail_contract: bool = False) -> Client:
    def handler(request: httpx.Request) -> httpx.Response:
        path = request.url.path
        if path.endswith("/versions/latest-stable") or "/versions/" in path:
            if fail_contract:
                return httpx.Response(500, json={"error": "nope"})
            return httpx.Response(200, json=_version_body())
        if "/egress/" in path:
            body = json.loads(request.content.decode())
            calls.append(body)
            payload = body[0] if isinstance(body, list) and body else {}
            return httpx.Response(200, json=_ok(payload if isinstance(payload, dict) else {}))
        return httpx.Response(404, json={"error": path})

    return Client(base_url="https://gw", api_key="k", transport=httpx.MockTransport(handler))


def _openai(text: str) -> Dict[str, Any]:
    return {"choices": [{"delta": {"content": text}}]}


def _openai_tool(text: str) -> Dict[str, Any]:
    return {"choices": [{"delta": {"tool_calls": [{"function": {"arguments": text}}]}}]}


def _anthropic(text: str) -> Dict[str, Any]:
    return {"type": "content_block_delta", "delta": {"type": "text_delta", "text": text}}


def _anthropic_json(text: str) -> Dict[str, Any]:
    return {
        "type": "content_block_delta",
        "delta": {"type": "input_json_delta", "partial_json": text},
    }


def _gate(calls: List[Any], **kwargs: Any) -> LLMGate:
    return LLMGate(
        api_key="k",
        contract_id=CID,
        llm=object(),
        client=_client(calls, **kwargs),
        provenance=False,
    )


GOOD = ['{"invoice_id":"INV-1",', '"total":4,', '"currency":"USD"}']
BAD = ['{"invoice_id":"INV-1",', '"total":-4,', '"currency":"USD"}']


def test_clean_stream_one_egress_and_parts_in_order():
    calls: List[Any] = []
    gate = _gate(calls)
    parts = list(gate.stream([_openai(c) for c in GOOD]))
    texts = [p.text for p in parts if p.chunk is not None]
    assert texts == GOOD
    assert parts[-1].done is True
    assert parts[-1].result is not None
    assert parts[-1].result.ok is True
    assert parts[-1].result.streamed is True
    assert parts[-1].result.aborted is False
    assert parts[-1].result.early_violations == []
    assert len(calls) == 1
    assert calls[0] == [{"invoice_id": "INV-1", "total": 4, "currency": "USD"}]
    paths = [f.path for p in parts for f in p.completed_fields]
    assert paths == ["invoice_id", "total", "currency"]


def test_bad_field_is_flagged_and_stream_continues():
    calls: List[Any] = []
    gate = _gate(calls)
    parts = list(gate.stream([_openai(c) for c in BAD], {"on_violation": "flag"}))
    assert [p.text for p in parts if not p.done] == BAD
    early = [v for p in parts for v in p.violations]
    assert early and early[0].kind.value == "range_violation"
    assert parts[-1].result.early_violations
    assert parts[-1].result.aborted is False
    assert len(calls) == 1


def test_abort_stops_pulling_and_closes():
    calls: List[Any] = []
    gate = _gate(calls)
    stream = _Chunks([_openai(c) for c in BAD])
    parts = list(gate.stream(stream, {"on_violation": "abort"}))
    assert stream.pulled == 2
    assert stream.closed is True
    assert parts[-1].aborted is True
    assert parts[-1].done is True
    assert parts[-1].result.aborted is True
    assert len(calls) == 1
    assert calls[0] == [{"invoice_id": "INV-1", "total": -4}]


def test_stream_true_without_streaming_raises():
    calls: List[Any] = []
    gate = _gate(calls)
    with pytest.raises(LLMResponseError, match="streaming responses are not supported"):
        gate.completion(model="m", messages=[], stream=True)
    assert calls == []


def test_streaming_without_stream_raises():
    calls: List[Any] = []
    gate = _gate(calls)
    with pytest.raises(LLMResponseError, match="streaming requires stream=True"):
        gate.completion(model="m", messages=[], streaming={"on_violation": "flag"})


def test_completion_opens_provider_stream():
    calls: List[Any] = []
    seen: Dict[str, Any] = {}

    class _LLM:
        class chat:
            class completions:
                @staticmethod
                def create(**kwargs):
                    seen.update(kwargs)
                    return [_openai(c) for c in GOOD]

    gate = LLMGate(
        api_key="k",
        contract_id=CID,
        llm=_LLM(),
        client=_client(calls),
        provenance=False,
    )
    parts = list(
        gate.completion(
            model="gpt-4o-mini",
            messages=[{"role": "user", "content": "json"}],
            stream=True,
            streaming={"on_violation": "flag"},
        )
    )
    assert seen["stream"] is True
    assert parts[-1].result.ok is True
    assert len(calls) == 1


def test_anthropic_and_openai_tool_shapes():
    calls: List[Any] = []
    gate = _gate(calls)
    parts = list(
        gate.stream(
            [_anthropic("ignored-event") and {"type": "message_start"}, _anthropic(GOOD[0]), _anthropic(GOOD[1]), _anthropic(GOOD[2])]
        )
    )
    assert parts[-1].result.ok is True
    tool_gate = _gate(calls)
    parts = list(tool_gate.stream([_openai_tool(c) for c in GOOD]))
    assert parts[-1].result.payload["currency"] == "USD"
    json_gate = _gate(calls)
    parts = list(json_gate.stream([_anthropic_json(c) for c in GOOD]))
    assert parts[-1].result.ok is True
    assert len(calls) == 3


def test_contract_fetch_failure_skips_early_checks():
    calls: List[Any] = []
    gate = _gate(calls, fail_contract=True)
    with pytest.warns(UserWarning, match="early stream checks"):
        parts = list(gate.stream([_openai(c) for c in BAD]))
    assert [v for p in parts for v in p.violations] == []
    assert len(calls) == 1
    assert parts[-1].result.streamed is True


def test_pinned_version_fetches_that_version():
    seen: List[str] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request.url.path)
        if request.url.path.endswith("/versions/1.2.3"):
            return httpx.Response(200, json=_version_body())
        if "/egress/" in request.url.path:
            body = json.loads(request.content.decode())
            return httpx.Response(200, json=_ok(body[0]))
        return httpx.Response(404, json={"error": request.url.path})

    gate = LLMGate(
        api_key="k",
        contract_id=CID,
        version="1.2.3",
        llm=object(),
        client=Client(base_url="https://gw", api_key="k", transport=httpx.MockTransport(handler)),
        provenance=False,
    )
    list(gate.stream([_openai(c) for c in GOOD]))
    assert any(path.endswith("/versions/1.2.3") for path in seen)
    assert not any(path.endswith("latest-stable") for path in seen)


@pytest.mark.asyncio
async def test_async_abort_and_flag():
    def handler(request: httpx.Request) -> httpx.Response:
        if "versions" in request.url.path:
            return httpx.Response(200, json=_version_body())
        body = json.loads(request.content.decode())
        return httpx.Response(200, json=_ok(body[0]))

    client = AsyncClient(base_url="https://gw", api_key="k", transport=httpx.MockTransport(handler))
    gate = AsyncLLMGate(api_key="k", contract_id=CID, llm=object(), client=client, provenance=False)
    stream = _AsyncChunks([_anthropic(c) for c in BAD])
    parts = [p async for p in gate.stream(stream, {"on_violation": "abort"})]
    assert stream.pulled == 2
    assert stream.closed is True
    assert parts[-1].aborted is True
    flag = [p async for p in gate.stream(_AsyncChunks([_openai(c) for c in BAD]), {"on_violation": "flag"})]
    assert flag[-1].result.early_violations
    assert flag[-1].done is True
    with pytest.raises(LLMResponseError, match="streaming responses are not supported"):
        gate.completion(model="m", messages=[], stream=True)
    await client.aclose()
