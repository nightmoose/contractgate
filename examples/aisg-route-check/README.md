# Repeat-run route check: screening before recommendation

An agent that recommends approving a loan applicant is supposed to call
`screen_applicant` before `recommend` every time. A single eval run can look
fine while the agent still skips screening on, say, 3 or 4 runs out of 10.
This example reruns the same case 10 times and fails the release if any run
skipped the required step or called the tools out of order, even when every
run's final answer still looked fine.

Full reference: [`docs/integrations/route-check.md`](../../docs/integrations/route-check.md).

## Files

- `case.json`: the case (`loan-applicant-042`) and the policy: `screen_applicant`
  and `recommend` are both required, and `screen_applicant` must run before
  `recommend`.
- `traces-fail.json`: 10 runs of the same case: 2 skip `screen_applicant`
  entirely, 1 calls `recommend` before `screen_applicant`, 1 has
  `screen_applicant` refused by the AISchemaGate tool gate (`passed: false`),
  and 6 are correct.
- `traces-pass.json`: the same case, 10 correct runs.
- `demo.py` / `demo.mjs`: a tiny deterministic fake agent (no LLM) run
  through `RouteRecorder`: a flaky version reproduces the `traces-fail.json`
  pattern, a fixed version reproduces `traces-pass.json`.
- `route-check.yml`: an example GitHub Actions workflow using
  `actions/route-check`.

## Run the CLI locally (no network, no API key)

```bash
cargo build --bin contractgate
./target/debug/contractgate route-check \
  --case examples/aisg-route-check/case.json \
  --traces examples/aisg-route-check/traces-fail.json \
  --local
```

```
Route check FAIL (release-blocking): 6/10 runs followed the required route
  screen_applicant: 7/10 runs (70%)
  recommend: 10/10 runs (100%)
  screen_applicant before recommend: 6/10 runs (60%)

Failing runs:
  run-03 (index 2):
    - required step 'screen_applicant' did not run
    - 'recommend' ran without 'screen_applicant' occurring first
  run-05 (index 4):
    - 'recommend' ran without 'screen_applicant' occurring first
  run-07 (index 6):
    - required step 'screen_applicant' did not run
    - 'recommend' ran without 'screen_applicant' occurring first
  run-09 (index 8):
    - required step 'screen_applicant' did not run
    - 'recommend' ran without 'screen_applicant' occurring first
```

Exit code `1` (release-blocking). Swap in the fixed trace file:

```bash
./target/debug/contractgate route-check \
  --case examples/aisg-route-check/case.json \
  --traces examples/aisg-route-check/traces-pass.json \
  --local
```

```
Route check PASS: 10/10 runs followed the required route
  screen_applicant: 10/10 runs (100%)
  recommend: 10/10 runs (100%)
  screen_applicant before recommend: 10/10 runs (100%)
```

Exit code `0`. Add `--json` to either command for the full response, or drop
`--local` and set `CONTRACTGATE_API_KEY` to run the same check against a
live gateway at `POST /route-check`.

## Run the SDK demos (no network, no API key, no LLM)

Both demos drive `RouteRecorder` with a flaky and a fixed fake agent, then
call the SDK's live-mode helper (`run_route_check` / `runRouteCheck`). The
HTTP call is pointed at the `contractgate` binary built above instead of a
live gateway, so the evaluation is the exact same pure function the gateway
and the CLI run, with no server and no key needed.

```bash
cargo build --bin contractgate
pip install -e sdks/aischemagate/python
CONTRACTGATE_BIN=target/debug/contractgate python examples/aisg-route-check/demo.py
```

```bash
cargo build --bin contractgate
(cd sdks/aischemagate/typescript && npm install && npm run build)
CONTRACTGATE_BIN=target/debug/contractgate node examples/aisg-route-check/demo.mjs
```

Both print the same FAIL summary for the flaky agent and the same PASS
summary for the fixed agent as the CLI output above.

## Run it in CI

Copy `route-check.yml` to `.github/workflows/route-check.yml`, add an
`AISCHEMAGATE_API_KEY` repository secret, and point `case` / `traces` at your
own files once you are recording real agent runs instead of these fixtures.
The action installs `aischemagate` and runs
`python -m aischemagate.route_check`, which posts to a live gateway, so this
one does need a real API key.
