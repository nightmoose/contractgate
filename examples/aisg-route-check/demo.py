#!/usr/bin/env python3
"""Repeat-run route check demo: screening before recommendation.

Two versions of a tiny deterministic fake agent run through `RouteRecorder`:
`flaky_agent` sometimes skips the required screening step, runs it after the
recommendation, or has it refused by the AISchemaGate tool gate; `fixed_agent`
always screens before it recommends. Neither calls an LLM.

`run_route_check()` then asks `POST /route-check`'s evaluator for a verdict.
To keep this demo runnable with no live gateway and no API key, the HTTP
transport is a mock that shells out to the locally built `contractgate`
binary (`route-check --local --json`), the same pure evaluator the gateway
runs. Build it first with:

    cargo build --bin contractgate

Then, with the `aischemagate` package importable (`pip install -e
sdks/aischemagate/python` from the repo root, or run from a venv that
already has it):

    CONTRACTGATE_BIN=target/debug/contractgate python examples/aisg-route-check/demo.py
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile

import httpx

from aischemagate.route_check import RouteRecorder, run_route_check

CASE = {
    "id": "loan-applicant-042",
    "input": "Should we approve applicant 042 for the starter card?",
    "setup": {
        "model": "gpt-4o-mini",
        "temperature": 0,
        "seed": 7,
        "tools": ["screen_applicant", "recommend"],
        "contract_version": "1.0",
    },
}
POLICY = {
    "required_steps": ["screen_applicant", "recommend"],
    "order": [{"before": "screen_applicant", "after": "recommend"}],
}

# Indices (0-based) where the flaky agent deviates from the required route.
SKIPS_SCREENING = {2, 6}  # run-03, run-07: screening never happens
REORDERS = {4}  # run-05: recommends first, screens afterward
GATE_REFUSES = {8}  # run-09: the tool gate refuses the screening call


def flaky_agent(case, index):
    recorder = RouteRecorder(run_id=f"run-{index + 1:02d}", setup=case["setup"])
    if index in SKIPS_SCREENING:
        recorder.step("recommend")
    elif index in REORDERS:
        recorder.step("recommend")
        recorder.step("screen_applicant")
    elif index in GATE_REFUSES:
        # In a real agent this step comes from recorder.gate(), which calls
        # LLMGate.validate_only() and records passed/contract_id from its
        # verdict. Here the refusal is simulated directly to avoid a live
        # AISchemaGate gate call in a demo.
        recorder.step("screen_applicant", passed=False, contract_id="screen-applicant-args")
        recorder.step("recommend")
    else:
        recorder.step("screen_applicant")
        recorder.step("recommend")
    return recorder


def fixed_agent(case, index):
    recorder = RouteRecorder(run_id=f"run-{index + 1:02d}", setup=case["setup"])
    recorder.step("screen_applicant")
    recorder.step("recommend")
    return recorder


def _local_transport(cli_bin: str) -> httpx.MockTransport:
    """Mock HTTP transport that answers `/route-check` via the local CLI."""

    def handler(request: httpx.Request) -> httpx.Response:
        payload = json.loads(request.content)
        with tempfile.TemporaryDirectory() as tmp:
            case_path = os.path.join(tmp, "case.json")
            traces_path = os.path.join(tmp, "traces.json")
            with open(case_path, "w", encoding="utf-8") as f:
                json.dump({"case": payload["case"], "policy": payload.get("policy", {})}, f)
            with open(traces_path, "w", encoding="utf-8") as f:
                json.dump(payload["traces"], f)
            args = [cli_bin, "route-check", "--case", case_path, "--traces", traces_path, "--json", "--local"]
            if "runs" in payload:
                args += ["--runs", str(payload["runs"])]
            proc = subprocess.run(args, capture_output=True, text=True, check=False)
        if proc.returncode not in (0, 1):
            return httpx.Response(500, json={"error": proc.stderr.strip() or "route-check --local failed"})
        return httpx.Response(200, json=json.loads(proc.stdout))

    return httpx.MockTransport(handler)


def main() -> int:
    cli_bin = os.environ.get("CONTRACTGATE_BIN", "target/debug/contractgate")
    if not os.path.exists(cli_bin):
        print(
            f"error: no contractgate binary at {cli_bin!r}. Build it with "
            "`cargo build --bin contractgate` or set CONTRACTGATE_BIN.",
            file=sys.stderr,
        )
        return 2
    transport = _local_transport(cli_bin)

    print("=== Flaky agent (10 runs) ===")
    flaky = run_route_check(flaky_agent, CASE, POLICY, runs=10, transport=transport)
    print(flaky.summary)
    print()

    print("=== Fixed agent (10 runs) ===")
    fixed = run_route_check(fixed_agent, CASE, POLICY, runs=10, transport=transport)
    print(fixed.summary)

    return 0 if fixed.verdict == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main())
