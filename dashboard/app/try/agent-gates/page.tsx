"use client";

import { useState } from "react";
import { publicPlaygroundValidate } from "@/lib/api";
import type { Violation } from "@/lib/api";
import {
  ACTION_CONTRACT_YAML,
  ACTION_FAIL_JSON,
  ACTION_PASS_JSON,
  DONE_CLAIM_CONTRACT_YAML,
  DONE_FAIL_JSON,
  DONE_PASS_JSON,
  STATE_MD_SAMPLE,
  STATUS_CONTRACT_YAML,
  STATUS_FAIL_JSON,
  STATUS_PASS_JSON,
  checkActionPolicy,
  parseMarkdownStatus,
  withCurrentMarkdownDate,
  withCurrentStatusTimestamp,
} from "@/lib/agent-gates";

const QUICKSTART_HREF =
  "https://github.com/nightmoose/contractgate/blob/staging/examples/agent-gates/README.md#run-it-in-one-line";
const MAX_INPUT_CHARS = 40_000;
const MAX_BODY_BYTES = 60 * 1024;

type TabKey = "status" | "done" | "post";

interface CombinedViolation extends Violation {
  source: "contract" | "policy";
}

function GateResult({
  loading,
  error,
  passed,
  violations,
}: {
  loading: boolean;
  error: string | null;
  passed: boolean | null;
  violations: CombinedViolation[];
}) {
  if (loading) return <p className="text-sm text-slate-500">Checking…</p>;
  if (error) {
    return (
      <p className="text-sm text-red-400 bg-red-900/20 border border-red-800/40 rounded p-3">
        {error}
      </p>
    );
  }
  if (passed === null) {
    return <p className="text-sm text-slate-600">Click Check to run the gate.</p>;
  }
  return (
    <div>
      <div
        className={`flex items-center gap-3 rounded-lg p-4 mb-4 ${
          passed ? "bg-green-900/30 border border-green-700/50" : "bg-red-900/30 border border-red-700/50"
        }`}
      >
        <span className="text-2xl">{passed ? "✅" : "❌"}</span>
        <p className={`text-lg font-bold ${passed ? "text-green-400" : "text-red-400"}`}>
          {passed ? "PASS" : "FAIL"}
        </p>
      </div>
      {violations.length > 0 && (
        <ul className="space-y-2">
          {violations.map((v, i) => (
            <li key={i} className="bg-red-900/20 border border-red-800/30 rounded-lg p-3">
              <div className="flex items-center gap-2 mb-1">
                <span className="text-xs bg-red-900/50 text-red-400 px-2 py-0.5 rounded font-mono">
                  {v.kind}
                </span>
                <span className="text-xs text-slate-400 font-mono">{v.field}</span>
                {v.source === "policy" && (
                  <span className="text-xs text-amber-400">policy.yaml</span>
                )}
              </div>
              <p className="text-sm text-slate-300">{v.message}</p>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function GateTab({
  contractYaml,
  passJson,
  failJson,
  allowMarkdown,
  markdownSample,
  isPost,
}: {
  contractYaml: string;
  passJson: string;
  failJson: string;
  allowMarkdown?: boolean;
  markdownSample?: string;
  isPost?: boolean;
}) {
  const [text, setText] = useState(passJson.trim());
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [passed, setPassed] = useState<boolean | null>(null);
  const [violations, setViolations] = useState<CombinedViolation[]>([]);

  const reset = () => {
    setPassed(null);
    setViolations([]);
    setError(null);
  };

  const check = async () => {
    setError(null);
    if (text.length > MAX_INPUT_CHARS) {
      setPassed(null);
      setViolations([]);
      setError(
        `That input is ${text.length.toLocaleString()} characters. The limit is ${MAX_INPUT_CHARS.toLocaleString()}.`,
      );
      return;
    }
    let event: unknown;
    try {
      const trimmed = text.trim();
      event =
        allowMarkdown && !(trimmed.startsWith("{") || trimmed.startsWith("["))
          ? parseMarkdownStatus(text)
          : JSON.parse(text);
    } catch (e) {
      setPassed(null);
      setViolations([]);
      setError(e instanceof Error ? e.message : String(e));
      return;
    }

    const bodyBytes = new TextEncoder().encode(
      JSON.stringify({ yaml_content: contractYaml, event }),
    ).length;
    if (bodyBytes > MAX_BODY_BYTES) {
      setPassed(null);
      setViolations([]);
      setError(
        `That check is ${bodyBytes.toLocaleString()} bytes. The limit is ${MAX_BODY_BYTES.toLocaleString()} bytes.`,
      );
      return;
    }

    setLoading(true);
    try {
      const r = await publicPlaygroundValidate(contractYaml, event);
      const contractViolations: CombinedViolation[] = r.violations.map((v) => ({
        ...v,
        source: "contract",
      }));
      const policyViolations: CombinedViolation[] = isPost
        ? checkActionPolicy(event as Record<string, unknown>).map((v) => ({ ...v, source: "policy" }))
        : [];
      setPassed(r.passed && policyViolations.length === 0);
      setViolations([...contractViolations, ...policyViolations]);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="grid grid-cols-1 xl:grid-cols-2 gap-6">
      <div className="space-y-3">
        <textarea
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            reset();
          }}
          className="w-full h-72 bg-[#0a0d12] text-blue-300 font-mono text-xs p-4 rounded-lg border border-[#1f2937] outline-none focus:border-green-700 resize-y"
          spellCheck={false}
        />
        <div className="flex flex-wrap gap-2">
          <button
            onClick={() => {
              setText(passJson.trim());
              reset();
            }}
            className="px-3 py-1.5 text-xs rounded-lg border border-[#1f2937] text-slate-300 hover:border-green-700 transition-colors"
          >
            Load passing example
          </button>
          <button
            onClick={() => {
              setText(failJson.trim());
              reset();
            }}
            className="px-3 py-1.5 text-xs rounded-lg border border-[#1f2937] text-slate-300 hover:border-red-700 transition-colors"
          >
            Load failing example
          </button>
          {allowMarkdown && markdownSample && (
            <button
              onClick={() => {
                setText(markdownSample.trim());
                reset();
              }}
              className="px-3 py-1.5 text-xs rounded-lg border border-[#1f2937] text-slate-300 hover:border-blue-700 transition-colors"
            >
              Load markdown example
            </button>
          )}
        </div>

        <button
          onClick={check}
          disabled={loading}
          className="w-full py-3 bg-green-600 hover:bg-green-500 disabled:opacity-50 text-white font-semibold rounded-lg transition-colors"
        >
          {loading ? "Checking…" : "▶  Check"}
        </button>

        {isPost && (
          <p className="text-xs text-slate-600">
            Also runs the X 280-character cap, required-tag and sender-domain checks from{" "}
            <code>policy.yaml</code>, client-side — the contract language can&rsquo;t express
            per-channel conditional rules.
          </p>
        )}
        {allowMarkdown && (
          <p className="text-xs text-slate-600">
            Paste JSON, or a status block. The last &ldquo;## &rdquo; heading is the one that is
            checked. It can be{" "}
            <code>END STATE (YYYY-MM-DD, H:MM AM/PM ET): UNFINISHED</code> with{" "}
            <code>- </code> lines under it, or a block that has its own &ldquo;End state:&rdquo; line.
          </p>
        )}
      </div>

      <div className="bg-[#111827] border border-[#1f2937] rounded-xl p-6">
        <h2 className="text-sm font-semibold text-slate-400 uppercase tracking-wider mb-4">
          Result
        </h2>
        <GateResult loading={loading} error={error} passed={passed} violations={violations} />
      </div>
    </div>
  );
}

const TABS: [TabKey, string][] = [
  ["status", "Status block"],
  ["done", "Done claim"],
  ["post", "Outgoing post"],
];

export default function AgentGatesTryPage() {
  const [tab, setTab] = useState<TabKey>("status");

  return (
    <div>
      <div className="mb-8 max-w-3xl">
        <h1 className="text-2xl font-bold">Agent self-check gates</h1>
        <p className="text-sm text-slate-400 mt-3 leading-relaxed">
          Put the gate in the line. AI agents are bad at grading their own work from inside the
          same context that produced it, so a status report, a done claim, or an outgoing post
          has to pass a contract before anyone trusts it.
        </p>
        <p className="text-sm text-slate-400 mt-2 leading-relaxed">
          A done claim must carry evidence — a repository, a commit, and a test result — and
          that evidence is checked mechanically, not by the model that wrote the claim. No
          account needed.
        </p>
        <p className="text-xs text-slate-500 mt-3 leading-relaxed">
          The checks on this page are the schema. The CLI also checks that the commit, the
          branch, and the URL are real.{" "}
          <a
            href={QUICKSTART_HREF}
            className="underline underline-offset-2 hover:text-slate-300"
            target="_blank"
            rel="noreferrer"
          >
            Quickstart
          </a>
        </p>
        <pre className="mt-3 overflow-x-auto rounded-lg border border-[#1f2937] bg-[#0a0d12] p-3 text-xs text-slate-400">
          <code>{`pip install contractgate
curl -fsSL https://raw.githubusercontent.com/nightmoose/contractgate/main/examples/agent-gates/agent_gate.py -o agent_gate.py
python3 agent_gate.py status my_status.json`}</code>
        </pre>
      </div>

      <div className="flex gap-2 mb-6">
        {TABS.map(([key, label]) => (
          <button
            key={key}
            onClick={() => setTab(key)}
            className={`px-4 py-2 text-sm rounded-lg border transition-colors ${
              tab === key
                ? "bg-green-600 border-green-600 text-white"
                : "border-[#1f2937] text-slate-400 hover:border-green-700"
            }`}
          >
            {label}
          </button>
        ))}
      </div>

      {tab === "status" && (
        <GateTab
          key="status"
          contractYaml={STATUS_CONTRACT_YAML}
          passJson={withCurrentStatusTimestamp(STATUS_PASS_JSON)}
          failJson={STATUS_FAIL_JSON}
          allowMarkdown
          markdownSample={withCurrentMarkdownDate(STATE_MD_SAMPLE)}
        />
      )}
      {tab === "done" && (
        <GateTab
          key="done"
          contractYaml={DONE_CLAIM_CONTRACT_YAML}
          passJson={DONE_PASS_JSON}
          failJson={DONE_FAIL_JSON}
        />
      )}
      {tab === "post" && (
        <GateTab
          key="post"
          contractYaml={ACTION_CONTRACT_YAML}
          passJson={ACTION_PASS_JSON}
          failJson={ACTION_FAIL_JSON}
          isPost
        />
      )}
    </div>
  );
}
