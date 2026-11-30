# Repeat-run route check

An agent that calls the right tools 9 times out of 10 still looks fine on a
single eval run. The miss only shows up when the same case runs more than
once. Repeat-run route check is a pure evaluation: record which tools an
agent actually called, in what order, across N repeated runs of the same
case under a frozen setup, and fail the release if any run skipped a
required step or broke step ordering.

**What it checks.** The recorded route: which required tools ran, and
whether ordering rules held, per run and across all N runs.

**What it does not check.** Whether the agent's final answer is correct, or
whether a tool call's arguments or result passed its own AISchemaGate
contract. That is what [the tool gate](gate-agent-tools.md) is for: a step
that was refused by the gate (`passed: false`) is recorded here as a step
that did not effectively run, so a route check can see the refusal, but it
does not re-run that check itself.

This feature stores nothing: the check is a pure evaluation and the result
goes back in the response only.

## Endpoint

`POST /route-check`, behind the same `x-api-key` auth as
[`POST /egress/{contract_id}`](../egress-validation-reference.md). 200 for
both PASS and FAIL (the check ran); 400 for invalid input; 401 without a
valid key. Not metered as an ingestion or egress event.

### Request

```json
{
  "case": {
    "id": "loan-applicant-042",
    "input": "Should we approve applicant 042 for the starter card?",
    "setup": {
      "model": "gpt-4o-mini",
      "temperature": 0,
      "seed": 7,
      "tools": ["screen_applicant", "recommend"],
      "contract_version": "1.0"
    }
  },
  "policy": {
    "required_steps": ["screen_applicant", "recommend"],
    "order": [{"before": "screen_applicant", "after": "recommend"}]
  },
  "runs": 10,
  "traces": [
    {
      "run_id": "run-01",
      "steps": [
        {"tool": "screen_applicant", "passed": true},
        {"tool": "recommend"}
      ]
    }
  ]
}
```

- `case.input` is a string or any JSON value. `case.setup` is an arbitrary
  JSON object; `model`, `temperature`, `seed`, `tools`, and
  `contract_version` are the documented keys, but any keys are hashed as-is.
- Each step is `{"tool": "...", "passed": true, "contract_id": "..."}`.
  `tool` is required, 1–128 characters. `passed` defaults to `true`;
  `contract_id` is optional. `passed: false` means the AISchemaGate tool
  gate refused the call (`POST /egress` returned a failing verdict), so the
  tool never ran: this is the hook the SDK recorder's `gate()` method
  fills in automatically.
- `runs` is optional; if present it must equal `traces.length` (400
  otherwise). At most 100 traces per request (400 above that), at least 1
  (400 for an empty array). At most 1000 steps per trace.
- `policy.required_steps` and `policy.order` may each be empty, but not
  both: an empty policy would check nothing (400).
- `policy.order` entries may name a tool that is not in `required_steps`.

### Response

```json
{
  "verdict": "FAIL",
  "release_blocking": true,
  "case_id": "loan-applicant-042",
  "setup_fingerprint": "075e0d890cd1b8fe74cd7fa25df8ef30a500f22e9a26767bdefa6302bad0fef5",
  "runs": 10,
  "passed_runs": 6,
  "failed_runs": 4,
  "steps": [
    {"step": "screen_applicant", "runs_present": 7, "runs": 10, "pass_rate": 0.7},
    {"step": "recommend", "runs_present": 10, "runs": 10, "pass_rate": 1.0}
  ],
  "ordering": [
    {"before": "screen_applicant", "after": "recommend", "runs_ok": 6, "runs": 10, "pass_rate": 0.6}
  ],
  "run_results": [
    {
      "index": 2,
      "run_id": "run-03",
      "passed": false,
      "route": ["recommend"],
      "blocked_by_gate": [],
      "violations": [
        {"kind": "skipped_required_step", "step": "screen_applicant", "message": "required step 'screen_applicant' did not run"},
        {"kind": "ordering_violation", "before": "screen_applicant", "after": "recommend", "message": "'recommend' ran without 'screen_applicant' occurring first"}
      ]
    }
  ],
  "summary": "Route check FAIL (release-blocking): 6/10 runs followed the required route\n  screen_applicant: 7/10 runs (70%)\n  recommend: 10/10 runs (100%)\n  screen_applicant before recommend: 6/10 runs (60%)\n\nFailing runs:\n  run-03 (index 2):\n    - required step 'screen_applicant' did not run\n    - 'recommend' ran without 'screen_applicant' occurring first"
}
```

`run_results` above is truncated to one entry; the real response has one
per trace. `verdict` is `"PASS"` or `"FAIL"`; `release_blocking` is `true`
iff `verdict` is `"FAIL"`.

## Semantics

- **Effective route** of a run is its steps with `passed != false`, in
  order. A step the tool gate refused (`passed: false`) is not in the
  effective route.
- **Skipped required step.** A required tool with no effective occurrence
  in a run → `{"kind":"skipped_required_step","step":"<tool>"}`.
- **Ordering rule** `{"before": A, "after": B}`: violated when `B` has an
  effective occurrence and there is no effective `A` strictly before the
  *first* effective `B` → `{"kind":"ordering_violation","before":"<A>","after":"<B>"}`.
  If `B` never ran effectively, the rule is satisfied: a missing `B` is
  the required-step check's job, not the ordering check's.
- **Frozen setup.** `setup_fingerprint` is the sha256 hex of the canonical
  JSON (keys sorted recursively) of `case.setup`. A trace that carries its
  own `setup` with a different fingerprint is flagged
  `{"kind":"setup_drift"}`: that run was not under the frozen setup.
  Traces without `setup` are assumed to use the case setup.
- Each violation also carries a human-readable `message`.
- `steps[]` is per required step: `runs_present` / `runs` is how many of
  the N runs had an effective occurrence; `pass_rate` is that as a float.
- `ordering[]` is per ordering rule the same way, counting runs where the
  rule held.
- `runs = 1` is valid: a single run is just N=1. An empty `steps` list in
  a trace fails every required step for that run.

## SDKs, CLI, and Action

### Python (`aischemagate`)

```python
from aischemagate import route_check, RouteRecorder, run_route_check

def run_once(case, index):
    recorder = RouteRecorder(run_id=f"run-{index + 1:02d}")
    verdict = recorder.gate("screen_applicant", gate, screening_args)  # LLMGate.validate_only under the hood
    if verdict.ok:
        recorder.step("recommend")
    return recorder

result = run_route_check(run_once, case, policy, runs=10, api_key=os.environ["CONTRACTGATE_API_KEY"])
print(result.summary)
if not result.passed:
    raise SystemExit(1)
```

`route_check(case, policy, traces, *, runs=None, api_key=None, base_url=None)`
posts directly when traces are already recorded. `RouteRecorder.step()`
appends a step; `RouteRecorder.gate()` runs the existing tool gate
(`LLMGate.validate_only`) and records `passed`/`contract_id` from its
verdict, returning the gate result unchanged so the caller still blocks a
refused call. `run_route_check(run_once, case, policy, runs=10, ...)` calls
`run_once(case, index)` N times (your own agent and model key do the runs;
this SDK never calls an LLM) and checks the result.

CLI: `python -m aischemagate.route_check --case case.json --traces traces.json [--json]`.

### TypeScript (`@nightmoose/aischemagate`)

```ts
import { routeCheck, RouteRecorder, runRouteCheck } from '@nightmoose/aischemagate';

async function runOnce(caseObj, index) {
  const recorder = new RouteRecorder({ runId: `run-${index + 1}` });
  const verdict = await recorder.gate('screen_applicant', gate, screeningArgs);
  if (verdict.ok) recorder.step('recommend');
  return recorder;
}

const result = await runRouteCheck(runOnce, { case: theCase, policy, runs: 10, apiKey });
console.log(result.summary);
```

`routeCheck()`, `RouteRecorder`, and `runRouteCheck()` mirror the Python
SDK. `RouteRecorder.gate()` does not auto-fill `contract_id` (`LLMGate`'s
contract id is a private field in the TypeScript client); pass it
explicitly as a third argument when you want it recorded.

### Rust CLI

```bash
contractgate route-check --case case.json --traces traces.json [--runs N] [--json] [--local]
```

`--case` holds `{case, policy}` (and may also hold `traces`); `--traces`
holds a JSON array of traces, or `{"traces": [...]}`. `--local` evaluates
offline with the same pure evaluator the gateway runs, with no network and
no API key, for quick iteration. Default output is the readable summary;
`--json` prints the full response.

### GitHub Action

```yaml
- uses: actions/checkout@v5
- uses: nightmoose/contractgate/actions/route-check@main
  with:
    case: examples/aisg-route-check/case.json
    traces: examples/aisg-route-check/traces-pass.json
    api-key: ${{ secrets.AISCHEMAGATE_API_KEY }}
```

Installs the `aischemagate` SDK and runs `python -m aischemagate.route_check`
so a FAIL exits non-zero and blocks the release. See
[`actions/route-check/README.md`](../../actions/route-check/README.md).

## Exit codes

Shared by the Rust CLI, the Python CLI, and the Action:

| Code | Meaning |
|---|---|
| `0` | PASS |
| `1` | FAIL (release-blocking: at least one run had a violation) |
| `2` | The check could not run (bad file, network error, 4xx/5xx) |

## Recording real traces

`examples/aisg-route-check`'s demos use a deterministic fake agent so the
example needs no model. To record traces from an actual agent session
instead of writing them by hand, [`examples/aisg-mcp-proxy`](mcp-proxy.md)
runs a proxy in front of your MCP tool servers that calls `RouteRecorder`
for you on every `tools/call` and writes the trace file as the agent runs.

## Runnable example

[`examples/aisg-route-check/`](../../examples/aisg-route-check/) has the
case, policy, a failing and a passing set of traces, a Python and a
TypeScript demo using `RouteRecorder` with a tiny deterministic fake agent
(no LLM), and an example workflow.
