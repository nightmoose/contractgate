import type { ReactNode } from "react";
import Link from "next/link";

function H2({ id, children }: { id: string; children: ReactNode }) {
  return (
    <h2 id={id} className="text-xl font-semibold text-slate-100 mt-12 mb-3 scroll-mt-8">
      {children}
    </h2>
  );
}

export default function RouteCheckDocsPage() {
  return (
    <div className="max-w-3xl min-w-0 py-10">
      <p className="text-sm text-slate-500 mb-3">
        <Link href="/docs" className="hover:text-green-400">
          Docs
        </Link>
        <span className="mx-2">/</span>
        <span className="text-slate-300">Repeat-run route check</span>
      </p>
      <h1 className="text-3xl font-bold text-slate-100 mb-3">Repeat-run route check</h1>
      <p className="text-slate-400 leading-relaxed mb-6">
        An agent that skips a required step on 1 run out of 10 can still look fine on a single
        eval, because the final answer reads the same either way. Repeat-run route check reruns
        the same case N times under a frozen setup and fails the release if any run skipped a
        required tool or called tools out of order.
      </p>

      <H2 id="what-it-checks">What it checks, and what it does not</H2>
      <p className="text-slate-300 text-sm leading-relaxed mb-3">
        It checks the recorded route: which required tools ran in each of the N runs, and whether
        ordering rules held. It does not check whether the agent&apos;s final answer is correct,
        and it does not itself validate a tool call&apos;s arguments or result against a
        contract, which is{" "}
        <a
          href="https://github.com/nightmoose/contractgate/blob/main/docs/integrations/gate-agent-tools.md"
          className="text-green-400 hover:underline"
        >
          the AISchemaGate tool gate
        </a>
        . A step the gate refused (<code className="text-slate-200">passed: false</code>) is
        recorded here as a step that did not effectively run, so a route check sees the refusal
        without re-running that check itself. Nothing is stored: the check is a pure evaluation
        and the result comes back in the response only.
      </p>

      <H2 id="demo">Demo: screening before recommendation</H2>
      <p className="text-slate-300 text-sm leading-relaxed mb-3">
        A loan-applicant agent is supposed to call <code className="text-slate-200">screen_applicant</code>{" "}
        before <code className="text-slate-200">recommend</code>, every time. Policy:
      </p>
      <pre className="bg-[#0d1117] border border-[#1f2937] rounded-lg p-4 overflow-x-auto text-sm text-slate-300 font-mono leading-relaxed mb-4">
{`{
  "required_steps": ["screen_applicant", "recommend"],
  "order": [{"before": "screen_applicant", "after": "recommend"}]
}`}
      </pre>

      <h3 className="text-base font-semibold text-slate-200 mt-6 mb-2">curl</h3>
      <pre className="bg-[#0d1117] border border-[#1f2937] rounded-lg p-4 overflow-x-auto text-sm text-slate-300 font-mono leading-relaxed mb-4">
{`curl -sS -X POST "https://api.datacontractgate.com/route-check" \\
  -H "x-api-key: $CONTRACTGATE_API_KEY" \\
  -H "content-type: application/json" \\
  -d '{
    "case": {
      "id": "loan-applicant-042",
      "input": "Should we approve applicant 042 for the starter card?",
      "setup": {"model": "gpt-4o-mini", "temperature": 0, "seed": 7,
                "tools": ["screen_applicant", "recommend"], "contract_version": "1.0"}
    },
    "policy": {
      "required_steps": ["screen_applicant", "recommend"],
      "order": [{"before": "screen_applicant", "after": "recommend"}]
    },
    "runs": 10,
    "traces": [ /* 10 recorded runs, see examples/aisg-route-check/traces-fail.json */ ]
  }'`}
      </pre>

      <h3 className="text-base font-semibold text-slate-200 mt-6 mb-2">Python</h3>
      <pre className="bg-[#0d1117] border border-[#1f2937] rounded-lg p-4 overflow-x-auto text-sm text-slate-300 font-mono leading-relaxed mb-4">
{`from aischemagate import RouteRecorder, run_route_check

def run_once(case, index):
    recorder = RouteRecorder(run_id=f"run-{index + 1:02d}")
    verdict = recorder.gate("screen_applicant", gate, screening_args)
    if verdict.ok:
        recorder.step("recommend")
    return recorder

result = run_route_check(run_once, case, policy, runs=10, api_key=api_key)
print(result.summary)
if not result.passed:
    raise SystemExit(1)`}
      </pre>

      <h3 className="text-base font-semibold text-slate-200 mt-6 mb-2">TypeScript</h3>
      <pre className="bg-[#0d1117] border border-[#1f2937] rounded-lg p-4 overflow-x-auto text-sm text-slate-300 font-mono leading-relaxed mb-4">
{`import { RouteRecorder, runRouteCheck } from '@nightmoose/aischemagate';

async function runOnce(caseObj, index) {
  const recorder = new RouteRecorder({ runId: \`run-\${index + 1}\` });
  const verdict = await recorder.gate('screen_applicant', gate, screeningArgs);
  if (verdict.ok) recorder.step('recommend');
  return recorder;
}

const result = await runRouteCheck(runOnce, { case: theCase, policy, runs: 10, apiKey });
console.log(result.summary);`}
      </pre>

      <h3 className="text-base font-semibold text-slate-200 mt-6 mb-2">CLI</h3>
      <pre className="bg-[#0d1117] border border-[#1f2937] rounded-lg p-4 overflow-x-auto text-sm text-slate-300 font-mono leading-relaxed mb-4">
{`contractgate route-check --case case.json --traces traces.json --local`}
      </pre>

      <h3 className="text-base font-semibold text-slate-200 mt-6 mb-2">GitHub Action</h3>
      <pre className="bg-[#0d1117] border border-[#1f2937] rounded-lg p-4 overflow-x-auto text-sm text-slate-300 font-mono leading-relaxed mb-4">
{`- uses: actions/checkout@v5
- uses: nightmoose/contractgate/actions/route-check@main
  with:
    case: examples/aisg-route-check/case.json
    traces: examples/aisg-route-check/traces-pass.json
    api-key: \${{ secrets.AISCHEMAGATE_API_KEY }}`}
      </pre>

      <H2 id="fail">FAIL: 4 of 10 runs skipped or reordered the step</H2>
      <p className="text-slate-300 text-sm leading-relaxed mb-3">
        <code className="text-slate-200">examples/aisg-route-check/traces-fail.json</code> has 2
        runs that skip <code className="text-slate-200">screen_applicant</code> entirely, 1 that
        calls <code className="text-slate-200">recommend</code> first, and 1 where the AISchemaGate
        tool gate refused the <code className="text-slate-200">screen_applicant</code> call
        (<code className="text-slate-200">passed: false</code>). Real output from{" "}
        <code className="text-slate-200">contractgate route-check --local</code> against that
        file:
      </p>
      <pre className="bg-[#0d1117] border border-[#1f2937] rounded-lg p-4 overflow-x-auto text-sm text-slate-300 font-mono leading-relaxed mb-4">
{`Route check FAIL (release-blocking): 6/10 runs followed the required route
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
    - 'recommend' ran without 'screen_applicant' occurring first`}
      </pre>
      <p className="text-slate-400 text-sm leading-relaxed">
        Exit code <code className="text-slate-200">1</code> (release-blocking). The per-step and
        per-ordering-rule pass rates (<code className="text-slate-200">70%</code>,{" "}
        <code className="text-slate-200">100%</code>, <code className="text-slate-200">60%</code>)
        are exactly what a single run would miss.
      </p>

      <H2 id="pass">PASS: the fixed version, 10 correct runs</H2>
      <p className="text-slate-300 text-sm leading-relaxed mb-3">
        Same case and policy, <code className="text-slate-200">examples/aisg-route-check/traces-pass.json</code>:
      </p>
      <pre className="bg-[#0d1117] border border-[#1f2937] rounded-lg p-4 overflow-x-auto text-sm text-slate-300 font-mono leading-relaxed mb-4">
{`Route check PASS: 10/10 runs followed the required route
  screen_applicant: 10/10 runs (100%)
  recommend: 10/10 runs (100%)
  screen_applicant before recommend: 10/10 runs (100%)`}
      </pre>
      <p className="text-slate-400 text-sm leading-relaxed">
        Exit code <code className="text-slate-200">0</code>. The full runnable example, including
        the Python and TypeScript demos that produce this same output with no LLM and no live
        gateway, is in{" "}
        <a
          href="https://github.com/nightmoose/contractgate/tree/main/examples/aisg-route-check"
          className="text-green-400 hover:underline"
        >
          examples/aisg-route-check/
        </a>
        .
      </p>

      <H2 id="exit-codes">Exit codes</H2>
      <p className="text-slate-300 text-sm leading-relaxed mb-3">
        Shared by the Rust CLI, the Python CLI, and the Action:
      </p>
      <ul className="list-disc pl-5 text-slate-300 text-sm space-y-1 mb-4">
        <li><code className="text-slate-200">0</code>: PASS</li>
        <li><code className="text-slate-200">1</code>: FAIL (release-blocking: at least one run had a violation)</li>
        <li><code className="text-slate-200">2</code>: the check could not run (bad file, network error, 4xx/5xx)</li>
      </ul>

      <p className="text-slate-400 text-sm leading-relaxed">
        Request shape, response shape, and the full evaluation semantics (skipped steps, ordering
        violations, frozen-setup drift):{" "}
        <a
          href="https://github.com/nightmoose/contractgate/blob/main/docs/integrations/route-check.md"
          className="text-green-400 hover:underline"
        >
          docs/integrations/route-check.md
        </a>
        .
      </p>
    </div>
  );
}
