import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  ACTION_CONTRACT_YAML,
  ACTION_FAIL_JSON,
  ACTION_PASS_JSON,
  DONE_CLAIM_CONTRACT_YAML,
  DONE_FAIL_JSON,
  DONE_PASS_JSON,
  POLICY_YAML,
  STATE_MD_SAMPLE,
  STATUS_CONTRACT_YAML,
  STATUS_FAIL_JSON,
  STATUS_PASS_JSON,
  checkActionPolicy,
  currentDateEt,
  formatHeadingDate,
  parseMarkdownStatus,
  withCurrentMarkdownDate,
  withCurrentStatusTimestamp,
  xWeightedLength,
} from "./agent-gates";

const here = dirname(fileURLToPath(import.meta.url));
const agentGatesRoot = join(here, "../../examples/agent-gates");

function onDisk(relative: string): string {
  return readFileSync(join(agentGatesRoot, relative), "utf8");
}

// ---------------------------------------------------------------------------
// Inline copies stay byte-for-byte in sync with examples/agent-gates/
// ---------------------------------------------------------------------------

test("inline contract YAML matches examples/agent-gates/contracts/", () => {
  assert.equal(STATUS_CONTRACT_YAML, onDisk("contracts/agent_status.yaml"));
  assert.equal(DONE_CLAIM_CONTRACT_YAML, onDisk("contracts/done_claim.yaml"));
  assert.equal(ACTION_CONTRACT_YAML, onDisk("contracts/agent_action.yaml"));
});

test("inline policy.yaml matches examples/agent-gates/policy.yaml", () => {
  assert.equal(POLICY_YAML, onDisk("policy.yaml"));
});

test("inline sample events match examples/agent-gates/examples/", () => {
  assert.equal(STATUS_PASS_JSON, onDisk("examples/agent_status.pass.json"));
  assert.equal(STATUS_FAIL_JSON, onDisk("examples/agent_status.fail.json"));
  assert.equal(DONE_PASS_JSON, onDisk("examples/done_claim.pass.json"));
  assert.equal(DONE_FAIL_JSON, onDisk("examples/done_claim.fail.json"));
  assert.equal(ACTION_PASS_JSON, onDisk("examples/agent_action.pass.json"));
  assert.equal(ACTION_FAIL_JSON, onDisk("examples/agent_action.fail.json"));
});

test("inline STATE.md sample matches examples/agent-gates/examples/state.sample.md", () => {
  assert.equal(STATE_MD_SAMPLE, onDisk("examples/state.sample.md"));
});

// ---------------------------------------------------------------------------
// X weighted length
// ---------------------------------------------------------------------------

test("xWeightedLength counts a URL as 23 chars, everything else as itself", () => {
  const text = "a".repeat(10) + " https://example.com/a-very-long-path-well-past-23-chars";
  assert.equal(xWeightedLength(text), 10 + 1 + 23);
  assert.equal(xWeightedLength("hello world"), "hello world".length);
});

// ---------------------------------------------------------------------------
// Markdown STATE.md parsing: takes the LAST block
// ---------------------------------------------------------------------------

test("parseMarkdownStatus reads an END STATE heading and the bullet lines under it", () => {
  const text = `Agent: claude-code

## Kickoff (2026-12-10, 9:00 AM ET)

End state: DONE
Summary: older block that must not win
Open items:
- stale item (owner: someone)

## END STATE (2026-12-14, 12:50 PM ET): UNFINISHED (dashboard page still needs a browser check)
- Fix status headings that carry the date (owner: platform-team)
- Keep the URL check off private addresses (owner: platform-team)
`;
  const status = parseMarkdownStatus(text);
  assert.equal(status.agent, "claude-code");
  assert.equal(status.end_state, "UNFINISHED");
  assert.equal(status.date_et, "2026-12-14T12:50:00-05:00");
  assert.equal(status.summary, "dashboard page still needs a browser check");
  assert.deepEqual(status.open_items, [
    { text: "Fix status headings that carry the date", owner: "platform-team" },
    { text: "Keep the URL check off private addresses", owner: "platform-team" },
  ]);
});

test("parseMarkdownStatus takes the last '## ' block with an End state: line", () => {
  const status = parseMarkdownStatus(STATE_MD_SAMPLE);
  assert.equal(status.agent, "claude-code");
  assert.equal(status.end_state, "DONE");
  assert.equal(status.date_et, "2026-12-14T11:50:00-05:00");
  assert.equal(status.waiting_on, "none");
  assert.deepEqual(status.open_items, [
    { text: "Wire the CLI into the nightly agent loop", owner: "platform-team" },
    { text: "Add a Rust-side catalog test once the contracts stabilize", owner: "claude-code" },
  ]);
});

// ---------------------------------------------------------------------------
// Policy checks (the Post tab's client-side layer, on top of the contract)
// ---------------------------------------------------------------------------

test("checkActionPolicy flags missing tags and a disallowed sender domain", () => {
  const violations = checkActionPolicy({
    channel: "x",
    text: "short post, no tag",
    required_tags: [],
    from: "agent@unapproved-sender.example",
  });
  const fields = violations.map((v) => v.field).sort();
  assert.deepEqual(fields, ["from", "required_tags"]);
});

test("a freshened status sample stays inside the contract's timestamp pattern", () => {
  const now = new Date("2026-12-14T17:50:00Z"); // 12:50 PM Eastern Standard Time
  const stamped = withCurrentStatusTimestamp(STATUS_PASS_JSON, now);
  const event = JSON.parse(stamped) as { date_et: string };
  assert.equal(event.date_et, "2026-12-14T12:50:00-05:00");
  assert.equal(currentDateEt(now), event.date_et);
  assert.equal(formatHeadingDate(now), "2026-12-14, 12:50 PM ET");
  const markdown = withCurrentMarkdownDate(STATE_MD_SAMPLE, now);
  const parsed = parseMarkdownStatus(markdown);
  assert.equal(parsed.date_et, "2026-12-14T12:50:00-05:00");
  assert.equal(parsed.end_state, "DONE");
});

test("the try page is public copy for AI agents and links the quickstart", () => {
  const page = readFileSync(join(here, "../app/try/agent-gates/page.tsx"), "utf8");
  const proxy = readFileSync(join(here, "../proxy.ts"), "utf8");
  assert.equal(/<AuthGate[\s>]/.test(page), false);
  assert.match(page, /AI agents/);
  assert.match(page, /Quickstart/);
  assert.match(page, /Put the gate in the line/);
  assert.equal(/pricing/i.test(page), false);
  assert.equal(/\bbots?\b/i.test(page), false);
  assert.match(proxy, /"\/try"/);
});

test("checkActionPolicy passes a post with the required tag and an allowed sender", () => {
  const violations = checkActionPolicy({
    channel: "x",
    text: "short post #ai-agent",
    required_tags: ["#ai-agent"],
    from: "agent@agents.example.com",
  });
  assert.deepEqual(violations, []);
});
