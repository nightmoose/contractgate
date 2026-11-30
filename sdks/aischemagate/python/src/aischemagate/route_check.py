"""Repeat-run route check (AISchemaGate): client, recorder, and CLI.

Records which tools an agent actually called, in what order, across N
repeated runs of the same case, and asks the gateway's pure evaluator
(``POST /route-check``) whether any run skipped a required step or broke
ordering. This module never calls an LLM and never judges whether an
answer is correct, only whether the recorded route matches the policy.
See ``docs/integrations/route-check.md``.

Public surface:
    route_check            posts a case/policy/traces payload, returns a result
    RouteCheckResult        parsed response
    RouteRecorder           records one run's steps, including gate() for
                             wiring in the existing AISchemaGate tool gate
    run_route_check         live mode: calls the caller's run_once() N times
    EXIT_PASS/EXIT_FAIL/EXIT_ERROR  exit codes shared with the CLI below

Run as ``python -m aischemagate.route_check --case case.json --traces
traces.json [--json]``; this is what the GitHub Action uses.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from dataclasses import dataclass, field
from typing import Any, Callable, Dict, List, Optional, Sequence, Union

import httpx

from contractgate import _transport as _t
from contractgate.exceptions import ConnectionError as _ConnectionError
from contractgate.exceptions import ContractGateError
from contractgate.llm import LLMGate, LLMGateResult

DEFAULT_BASE_URL = "https://api.datacontractgate.com"
DEFAULT_RUNS = 10
MAX_RUNS = 100

# Exit codes, shared with the Rust CLI (`contractgate route-check`).
EXIT_PASS = 0
EXIT_FAIL = 1
EXIT_ERROR = 2

__all__ = [
    "route_check",
    "RouteCheckResult",
    "RouteRecorder",
    "run_route_check",
    "DEFAULT_BASE_URL",
    "DEFAULT_RUNS",
    "MAX_RUNS",
    "EXIT_PASS",
    "EXIT_FAIL",
    "EXIT_ERROR",
]


@dataclass(frozen=True)
class RouteCheckResult:
    """Parsed response from ``POST /route-check``."""

    verdict: str
    release_blocking: bool
    passed: bool
    summary: str
    steps: List[Dict[str, Any]]
    ordering: List[Dict[str, Any]]
    runs_detail: List[Dict[str, Any]]
    raw: Dict[str, Any]

    @classmethod
    def from_dict(cls, body: Dict[str, Any]) -> "RouteCheckResult":
        verdict = body.get("verdict", "")
        return cls(
            verdict=verdict,
            release_blocking=bool(body.get("release_blocking")),
            passed=verdict == "PASS",
            summary=body.get("summary", ""),
            steps=list(body.get("steps") or []),
            ordering=list(body.get("ordering") or []),
            runs_detail=list(body.get("run_results") or []),
            raw=body,
        )


def route_check(
    case: Dict[str, Any],
    policy: Dict[str, Any],
    traces: List[Dict[str, Any]],
    *,
    runs: Optional[int] = None,
    api_key: Optional[str] = None,
    base_url: Optional[str] = None,
    timeout: Optional[float] = None,
    transport: Optional[httpx.BaseTransport] = None,
) -> RouteCheckResult:
    """POST ``/route-check`` and return the parsed result.

    ``api_key``/``base_url`` fall back to ``CONTRACTGATE_API_KEY`` /
    ``CONTRACTGATE_BASE_URL`` exactly like ``contractgate.Client`` and
    ``LLMGate``. Raises the existing ``contractgate`` error classes on HTTP
    errors (``AuthError``, ``BadRequestError``, ``ServerError``, ...).
    """
    resolved_key = api_key or os.environ.get("CONTRACTGATE_API_KEY")
    resolved_base = base_url or os.environ.get("CONTRACTGATE_BASE_URL") or DEFAULT_BASE_URL
    resolved_timeout = timeout if timeout is not None else _t.DEFAULT_TIMEOUT_S

    body: Dict[str, Any] = {"case": case, "policy": policy, "traces": traces}
    if runs is not None:
        body["runs"] = runs

    cfg = _t.TransportConfig(
        base_url=resolved_base,
        api_key=resolved_key,
        org_id=None,
        timeout=resolved_timeout,
    )
    spec = _t.RequestSpec(
        method="POST",
        url=cfg.url("/route-check"),
        headers=cfg.headers({"Content-Type": "application/json"}),
        params=None,
        json_body=body,
        timeout=resolved_timeout,
    )
    try:
        with httpx.Client(transport=transport, timeout=resolved_timeout) as http:
            r = http.request(
                spec.method,
                spec.url,
                headers=spec.headers,
                params=spec.params,
                json=spec.json_body,
                timeout=spec.timeout,
            )
    except httpx.HTTPError as e:
        raise _ConnectionError(str(e)) from e
    _, resp_body = _t.decode_response(r.status_code, r.content)
    return RouteCheckResult.from_dict(resp_body)


def _resolved_contract_id(gate: LLMGate) -> Optional[str]:
    """Best-effort resolved contract id for a recorded step.

    ``LLMGateResult`` does not echo the contract id back, so this reads it
    off the ``LLMGate`` instance it was given. ``_resolve`` just normalizes
    an already-UUID id and otherwise hits the cache ``validate_only``
    already populated, so this makes no extra network call.
    """
    try:
        return gate._resolve(gate._contract_id)  # noqa: SLF001
    except ContractGateError:
        return None


@dataclass
class RouteRecorder:
    """Records one run's route for a repeat-run route check.

    ``step()`` appends a step directly; ``gate()`` runs the existing
    AISchemaGate tool gate (``LLMGate.validate_only``) on a tool call's
    arguments, records the step from the gate's verdict, and returns the
    gate result unchanged so the caller still blocks a refused call.
    """

    run_id: Optional[str] = None
    setup: Optional[Dict[str, Any]] = None
    steps: List[Dict[str, Any]] = field(default_factory=list)

    def step(
        self,
        tool: str,
        passed: bool = True,
        contract_id: Optional[str] = None,
    ) -> Dict[str, Any]:
        entry: Dict[str, Any] = {"tool": tool, "passed": passed}
        if contract_id is not None:
            entry["contract_id"] = contract_id
        self.steps.append(entry)
        return entry

    def gate(self, tool: str, gate: LLMGate, payload: Dict[str, Any]) -> LLMGateResult:
        result = gate.validate_only(payload)
        self.step(tool, passed=result.ok, contract_id=_resolved_contract_id(gate))
        return result

    def trace(
        self,
        run_id: Optional[str] = None,
        setup: Optional[Dict[str, Any]] = None,
    ) -> Dict[str, Any]:
        out: Dict[str, Any] = {"steps": list(self.steps)}
        resolved_run_id = run_id if run_id is not None else self.run_id
        if resolved_run_id is not None:
            out["run_id"] = resolved_run_id
        resolved_setup = setup if setup is not None else self.setup
        if resolved_setup is not None:
            out["setup"] = resolved_setup
        return out


def run_route_check(
    run_once: Callable[[Dict[str, Any], int], Union[Dict[str, Any], RouteRecorder]],
    case: Dict[str, Any],
    policy: Dict[str, Any],
    *,
    runs: int = DEFAULT_RUNS,
    api_key: Optional[str] = None,
    base_url: Optional[str] = None,
    timeout: Optional[float] = None,
    transport: Optional[httpx.BaseTransport] = None,
) -> RouteCheckResult:
    """Live mode: call ``run_once(case, run_index)`` ``runs`` times, then check.

    The caller's own agent and model key do the runs; this SDK never calls
    an LLM. ``run_once`` returns either a trace dict or a ``RouteRecorder``
    (its ``trace()`` is taken).
    """
    if not 1 <= runs <= MAX_RUNS:
        raise ValueError(f"runs must be between 1 and {MAX_RUNS}")

    traces: List[Dict[str, Any]] = []
    for index in range(runs):
        outcome = run_once(case, index)
        trace = outcome.trace() if isinstance(outcome, RouteRecorder) else outcome
        traces.append(trace)

    return route_check(
        case,
        policy,
        traces,
        runs=runs,
        api_key=api_key,
        base_url=base_url,
        timeout=timeout,
        transport=transport,
    )


# ---------------------------------------------------------------------------
# CLI: `python -m aischemagate.route_check`
# ---------------------------------------------------------------------------


def _load_json_file(path: str) -> Any:
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def _extract_traces(case_file: Dict[str, Any], traces_path: Optional[str]) -> Optional[Any]:
    if traces_path is not None:
        traces_file = _load_json_file(traces_path)
        if isinstance(traces_file, dict):
            return traces_file.get("traces")
        return traces_file
    return case_file.get("traces")


def _build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="python -m aischemagate.route_check",
        description=(
            "Repeat-run route check (AISchemaGate): evaluate a recorded agent "
            "route against a policy across N runs."
        ),
    )
    parser.add_argument("--case", required=True, help="JSON file holding {case, policy} (and optionally traces).")
    parser.add_argument(
        "--traces",
        help="JSON file holding a traces array, or {traces: [...]}. "
        "Required unless --case already carries traces.",
    )
    parser.add_argument("--runs", type=int, default=None, help="Override runs sent in the request.")
    parser.add_argument("--json", action="store_true", help="Emit the full JSON result instead of the summary.")
    parser.add_argument("--api-key", default=None, help="API key (default: $CONTRACTGATE_API_KEY).")
    parser.add_argument(
        "--base-url",
        default=None,
        help=f"Gateway URL (default: $CONTRACTGATE_BASE_URL or {DEFAULT_BASE_URL}).",
    )
    return parser


def main(argv: Optional[Sequence[str]] = None) -> int:
    """Entry point for ``python -m aischemagate.route_check``.

    Exit codes: 0 PASS, 1 FAIL (release-blocking), 2 the check could not
    run (bad file, network error, 4xx/5xx).
    """
    args = _build_arg_parser().parse_args(argv)

    try:
        case_file = _load_json_file(args.case)
    except (OSError, json.JSONDecodeError) as e:
        print(f"error: reading {args.case}: {e}", file=sys.stderr)
        return EXIT_ERROR

    case = case_file.get("case")
    policy = case_file.get("policy") or {}
    try:
        traces = _extract_traces(case_file, args.traces)
    except (OSError, json.JSONDecodeError) as e:
        print(f"error: reading {args.traces}: {e}", file=sys.stderr)
        return EXIT_ERROR

    if case is None or traces is None:
        print("error: no traces: pass --traces <file> or include traces in --case", file=sys.stderr)
        return EXIT_ERROR

    try:
        result = route_check(
            case,
            policy,
            traces,
            runs=args.runs,
            api_key=args.api_key,
            base_url=args.base_url,
        )
    except ContractGateError as e:
        print(f"error: {e}", file=sys.stderr)
        return EXIT_ERROR

    if args.json:
        print(json.dumps(result.raw))
    else:
        print(result.summary)
    return EXIT_FAIL if result.verdict == "FAIL" else EXIT_PASS


if __name__ == "__main__":  # pragma: no cover
    sys.exit(main())
