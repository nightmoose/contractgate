"""Repeat-run route check (AISchemaGate). HTTP is mocked; no live network."""

from __future__ import annotations

import json
import sys
from typing import Any, Dict, List

import httpx
import pytest

from aischemagate.route_check import (
    EXIT_ERROR,
    EXIT_FAIL,
    EXIT_PASS,
    RouteCheckResult,
    RouteRecorder,
    main,
    route_check,
    run_route_check,
)
from contractgate import AuthError
from contractgate.llm import LLMGate
from gateway import CONTRACT_UUID, client_for, fail_egress, ok_egress

# `aischemagate.route_check` the module and `aischemagate.route_check` the
# re-exported function share a name once `aischemagate/__init__.py` runs, so
# `sys.modules` (not attribute access) is the reliable way to reach the
# module object for monkeypatching its `route_check` global.
route_check_module = sys.modules["aischemagate.route_check"]

CASE = {"id": "loan-applicant-042", "input": "Should we approve?", "setup": {"model": "gpt-4o-mini"}}
POLICY = {
    "required_steps": ["screen_applicant", "recommend"],
    "order": [{"before": "screen_applicant", "after": "recommend"}],
}


def _pass_body() -> Dict[str, Any]:
    return {
        "verdict": "PASS",
        "release_blocking": False,
        "case_id": CASE["id"],
        "setup_fingerprint": "abc123",
        "runs": 1,
        "passed_runs": 1,
        "failed_runs": 0,
        "steps": [{"step": "screen_applicant", "runs_present": 1, "runs": 1, "pass_rate": 1.0}],
        "ordering": [{"before": "screen_applicant", "after": "recommend", "runs_ok": 1, "runs": 1, "pass_rate": 1.0}],
        "run_results": [{"index": 0, "run_id": "run-01", "passed": True, "route": ["screen_applicant", "recommend"], "blocked_by_gate": [], "violations": []}],
        "summary": "Route check PASS: 1/1 runs followed the required route",
    }


def _fail_body() -> Dict[str, Any]:
    body = _pass_body()
    body.update(
        verdict="FAIL",
        release_blocking=True,
        passed_runs=0,
        failed_runs=1,
        summary="Route check FAIL (release-blocking): 0/1 runs followed the required route",
    )
    body["run_results"][0]["passed"] = False
    body["run_results"][0]["violations"] = [
        {"kind": "skipped_required_step", "step": "screen_applicant", "message": "required step 'screen_applicant' did not run"}
    ]
    return body


# ---------------------------------------------------------------------------
# route_check(): request shape + response parsing
# ---------------------------------------------------------------------------


def test_posts_case_policy_traces_and_runs():
    seen: Dict[str, Any] = {}

    def handler(request: httpx.Request) -> httpx.Response:
        seen["path"] = request.url.path
        seen["key"] = request.headers.get("x-api-key")
        seen["body"] = json.loads(request.content)
        return httpx.Response(200, json=_pass_body())

    traces = [{"steps": [{"tool": "screen_applicant"}, {"tool": "recommend"}]}]
    result = route_check(
        CASE,
        POLICY,
        traces,
        runs=1,
        api_key="k",
        base_url="https://gw",
        transport=httpx.MockTransport(handler),
    )
    assert seen["path"] == "/route-check"
    assert seen["key"] == "k"
    assert seen["body"] == {"case": CASE, "policy": POLICY, "traces": traces, "runs": 1}
    assert isinstance(result, RouteCheckResult)


def test_pass_result_parsed():
    def handler(request: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json=_pass_body())

    result = route_check(CASE, POLICY, [{"steps": []}], api_key="k", transport=httpx.MockTransport(handler))
    assert result.verdict == "PASS"
    assert result.passed is True
    assert result.release_blocking is False
    assert result.steps[0]["step"] == "screen_applicant"
    assert result.ordering[0]["after"] == "recommend"
    assert result.runs_detail[0]["run_id"] == "run-01"
    assert result.raw["case_id"] == CASE["id"]


def test_fail_result_parsed():
    def handler(request: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json=_fail_body())

    result = route_check(CASE, POLICY, [{"steps": []}], api_key="k", transport=httpx.MockTransport(handler))
    assert result.verdict == "FAIL"
    assert result.passed is False
    assert result.release_blocking is True
    assert result.runs_detail[0]["violations"][0]["kind"] == "skipped_required_step"


def test_http_error_raises_existing_error_class():
    def handler(request: httpx.Request) -> httpx.Response:
        return httpx.Response(401, json={"error": "unauthorized"})

    with pytest.raises(AuthError):
        route_check(CASE, POLICY, [{"steps": []}], api_key="bad", transport=httpx.MockTransport(handler))


def test_env_vars_used_when_args_omitted(monkeypatch):
    monkeypatch.setenv("CONTRACTGATE_API_KEY", "env-key")
    monkeypatch.setenv("CONTRACTGATE_BASE_URL", "https://env-gw")
    seen: Dict[str, Any] = {}

    def handler(request: httpx.Request) -> httpx.Response:
        seen["url"] = str(request.url)
        seen["key"] = request.headers.get("x-api-key")
        return httpx.Response(200, json=_pass_body())

    route_check(CASE, POLICY, [{"steps": []}], transport=httpx.MockTransport(handler))
    assert seen["key"] == "env-key"
    assert seen["url"].startswith("https://env-gw")


# ---------------------------------------------------------------------------
# RouteRecorder
# ---------------------------------------------------------------------------


def test_recorder_step_and_trace():
    recorder = RouteRecorder(run_id="run-07", setup={"model": "gpt-4o-mini"})
    recorder.step("screen_applicant")
    recorder.step("recommend", passed=True, contract_id="c-1")
    trace = recorder.trace()
    assert trace["run_id"] == "run-07"
    assert trace["setup"] == {"model": "gpt-4o-mini"}
    assert trace["steps"] == [
        {"tool": "screen_applicant", "passed": True},
        {"tool": "recommend", "passed": True, "contract_id": "c-1"},
    ]


def test_recorder_trace_overrides_win_over_constructor_defaults():
    recorder = RouteRecorder(run_id="default-id")
    recorder.step("recommend")
    trace = recorder.trace(run_id="override-id", setup={"seed": 1})
    assert trace["run_id"] == "override-id"
    assert trace["setup"] == {"seed": 1}


def test_recorder_gate_records_passing_step_and_returns_gate_result_unchanged():
    body = ok_egress({"applicant": 42})
    gate = LLMGate(api_key="k", contract_id=CONTRACT_UUID, client=client_for(lambda r: httpx.Response(200, json=body)))
    try:
        recorder = RouteRecorder()
        gate_result = recorder.gate("screen_applicant", gate, {"applicant": 42})
    finally:
        gate.close()
    assert gate_result.ok is True
    assert gate_result.payload == {"applicant": 42}
    assert recorder.steps == [{"tool": "screen_applicant", "passed": True, "contract_id": CONTRACT_UUID}]


def test_recorder_gate_records_refused_step_as_not_passed():
    body = fail_egress("applicant", "missing required field", "missing_required_field")
    gate = LLMGate(api_key="k", contract_id=CONTRACT_UUID, client=client_for(lambda r: httpx.Response(422, json=body)))
    try:
        recorder = RouteRecorder()
        gate_result = recorder.gate("screen_applicant", gate, {})
    finally:
        gate.close()
    assert gate_result.ok is False
    assert recorder.steps[0]["tool"] == "screen_applicant"
    assert recorder.steps[0]["passed"] is False


# ---------------------------------------------------------------------------
# run_route_check(): live mode drives run_once() N times
# ---------------------------------------------------------------------------


def test_run_route_check_calls_run_once_n_times_and_sends_n_traces():
    calls: List[int] = []
    seen_body: Dict[str, Any] = {}

    def run_once(case: Dict[str, Any], index: int) -> Dict[str, Any]:
        calls.append(index)
        return {"run_id": f"run-{index}", "steps": [{"tool": "screen_applicant"}, {"tool": "recommend"}]}

    def handler(request: httpx.Request) -> httpx.Response:
        seen_body["body"] = json.loads(request.content)
        return httpx.Response(200, json=_pass_body())

    run_route_check(
        run_once,
        CASE,
        POLICY,
        runs=3,
        api_key="k",
        transport=httpx.MockTransport(handler),
    )
    assert calls == [0, 1, 2]
    assert len(seen_body["body"]["traces"]) == 3
    assert seen_body["body"]["runs"] == 3


def test_run_route_check_accepts_route_recorder_from_run_once():
    def run_once(case: Dict[str, Any], index: int) -> RouteRecorder:
        recorder = RouteRecorder(run_id=f"run-{index}")
        recorder.step("screen_applicant")
        recorder.step("recommend")
        return recorder

    seen_body: Dict[str, Any] = {}

    def handler(request: httpx.Request) -> httpx.Response:
        seen_body["body"] = json.loads(request.content)
        return httpx.Response(200, json=_pass_body())

    run_route_check(run_once, CASE, POLICY, runs=2, api_key="k", transport=httpx.MockTransport(handler))
    assert seen_body["body"]["traces"] == [
        {"run_id": "run-0", "steps": [{"tool": "screen_applicant", "passed": True}, {"tool": "recommend", "passed": True}]},
        {"run_id": "run-1", "steps": [{"tool": "screen_applicant", "passed": True}, {"tool": "recommend", "passed": True}]},
    ]


def test_run_route_check_rejects_out_of_range_runs():
    with pytest.raises(ValueError, match="between 1 and 100"):
        run_route_check(lambda case, index: {"steps": []}, CASE, POLICY, runs=0)
    with pytest.raises(ValueError, match="between 1 and 100"):
        run_route_check(lambda case, index: {"steps": []}, CASE, POLICY, runs=101)


# ---------------------------------------------------------------------------
# CLI: `python -m aischemagate.route_check`
# ---------------------------------------------------------------------------


def test_cli_exit_pass(tmp_path, monkeypatch):
    case_file = tmp_path / "case.json"
    traces_file = tmp_path / "traces.json"
    case_file.write_text(json.dumps({"case": CASE, "policy": POLICY}))
    traces_file.write_text(json.dumps([{"steps": [{"tool": "screen_applicant"}, {"tool": "recommend"}]}]))

    monkeypatch.setattr(
        route_check_module,
        "route_check",
        lambda *a, **k: RouteCheckResult.from_dict(_pass_body()),
    )
    code = main(["--case", str(case_file), "--traces", str(traces_file)])
    assert code == EXIT_PASS


def test_cli_exit_fail(tmp_path, monkeypatch, capsys):
    case_file = tmp_path / "case.json"
    traces_file = tmp_path / "traces.json"
    case_file.write_text(json.dumps({"case": CASE, "policy": POLICY}))
    traces_file.write_text(json.dumps({"traces": [{"steps": []}]}))

    monkeypatch.setattr(
        route_check_module,
        "route_check",
        lambda *a, **k: RouteCheckResult.from_dict(_fail_body()),
    )
    code = main(["--case", str(case_file), "--traces", str(traces_file), "--json"])
    assert code == EXIT_FAIL
    out = json.loads(capsys.readouterr().out)
    assert out["verdict"] == "FAIL"


def test_cli_exit_error_on_missing_case_file(tmp_path):
    code = main(["--case", str(tmp_path / "missing.json")])
    assert code == EXIT_ERROR


def test_cli_exit_error_on_http_failure(tmp_path, monkeypatch):
    case_file = tmp_path / "case.json"
    case_file.write_text(json.dumps({"case": CASE, "policy": POLICY, "traces": [{"steps": []}]}))

    def boom(*a: Any, **k: Any) -> Any:
        raise AuthError("unauthorized", status=401, body={"error": "unauthorized"})

    monkeypatch.setattr(route_check_module, "route_check", boom)
    code = main(["--case", str(case_file)])
    assert code == EXIT_ERROR


def test_cli_exit_error_when_no_traces_available(tmp_path):
    case_file = tmp_path / "case.json"
    case_file.write_text(json.dumps({"case": CASE, "policy": POLICY}))
    code = main(["--case", str(case_file)])
    assert code == EXIT_ERROR
