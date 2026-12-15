/**
 * Agent self-check gates — shared data and client-side helpers for
 * /try/agent-gates.
 *
 * The contract YAML, policy and sample events below are inline copies of
 * the files in examples/agent-gates/ at the repo root (a page bundled for
 * the browser can't `fs.readFileSync` them at request time). They are kept
 * in sync by lib/agent-gates.test.ts, which reads the real files and
 * compares. If you change one side, update the other and re-run that test.
 *
 * The weighted-length, markdown-parsing and policy-check functions below
 * are a TypeScript port of the same logic in examples/agent-gates/agent_gate.py.
 * Evidence verification (commit/branch/url checks for `done --verify`) is
 * CLI-only — see the README linked from the page.
 */

export const STATUS_CONTRACT_YAML = "version: \"1.0\"\nname: \"agent_status\"\ndescription: >\n  A status report an agent posts about its own progress: what it did,\n  what is still open, and who is blocking it. Mechanical gate for the\n  \"agent self-check\" pattern — catch a stale or malformed report before\n  it reaches a human or another agent.\n\nontology:\n  entities:\n    - name: agent\n      type: string\n      required: true\n      min_length: 1\n    - name: date_et\n      type: timestamp\n      required: true\n      # RFC 3339 date-time, Eastern Time offset only (-05:00 standard,\n      # -04:00 daylight). A UTC or other-zone timestamp is rejected so a\n      # report can't silently drift onto a different clock.\n      pattern: \"^\\\\d{4}-\\\\d{2}-\\\\d{2}T\\\\d{2}:\\\\d{2}:\\\\d{2}(\\\\.\\\\d+)?(-05:00|-04:00)$\"\n    - name: end_state\n      type: string\n      required: true\n      enum: [\"DONE\", \"UNFINISHED\", \"CANNOT FINISH\"]\n    - name: summary\n      type: string\n      required: true\n      min_length: 1\n    - name: open_items\n      type: array\n      required: true\n      items:\n        name: item\n        type: object\n        properties:\n          - name: text\n            type: string\n            required: true\n            min_length: 1\n          - name: owner\n            type: string\n            required: true\n            min_length: 1\n    - name: waiting_on\n      type: string\n      required: false\n\nquality:\n  - field: date_et\n    type: freshness\n    max_age_seconds: 86400\n    description: \"A status report older than 24h is stale; re-check before trusting it.\"\n";

export const DONE_CLAIM_CONTRACT_YAML = "version: \"1.0\"\nname: \"done_claim\"\ndescription: >\n  A claim that some piece of work is done. The contract makes evidence\n  mandatory, not optional — a claim with no repo, commit and test result\n  attached fails to validate at all, before anyone checks whether the\n  evidence itself is true.\n\nontology:\n  entities:\n    - name: claim\n      type: string\n      required: true\n      min_length: 1\n    - name: agent\n      type: string\n      required: true\n      min_length: 1\n    - name: evidence\n      type: object\n      required: true\n      properties:\n        - name: repo\n          type: string\n          required: true\n          pattern: \"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$\"\n        - name: commit_sha\n          type: string\n          required: true\n          pattern: \"^[0-9a-f]{7,40}$\"\n        - name: branch\n          type: string\n          required: true\n          min_length: 1\n        - name: url\n          type: string\n          required: false\n          format: uri\n        - name: test_command\n          type: string\n          required: true\n          min_length: 1\n        - name: test_result\n          type: string\n          required: true\n          enum: [\"passed\", \"failed\"]\n        - name: tests_passed\n          type: integer\n          required: true\n          min: 0\n        - name: tests_total\n          type: integer\n          required: true\n          min: 0\n\ncross_field:\n  - field: evidence.tests_passed\n    op: lte\n    other: evidence.tests_total\n    description: \"tests_passed can't exceed tests_total — catches a miscounted or invented number.\"\n";

export const ACTION_CONTRACT_YAML = "version: \"1.0\"\nname: \"agent_action\"\ndescription: >\n  An outgoing post or message an agent is about to send. The contract\n  covers shape (channel, required fields); the channel-specific length\n  cap, required tags and sender-domain allowlist are per-channel policy\n  that this contract language can't express as conditional rules, so\n  they are checked by agent_gate.py's `action` command against\n  policy.yaml instead (documented in the README).\n\nontology:\n  entities:\n    - name: channel\n      type: string\n      required: true\n      enum: [\"x\", \"email\", \"slack\"]\n    - name: text\n      type: string\n      required: true\n      min_length: 1\n    - name: required_tags\n      type: array\n      required: true\n      items:\n        name: tag\n        type: string\n    - name: from\n      type: string\n      required: true\n      min_length: 1\n";

export const POLICY_YAML = "# Policy for `agent_gate.py action`. Checks the contract language can't\n# express as conditional-on-channel rules: the X character cap, which tags\n# must be present, and which sender domains are allowed to post at all.\nallowed_sender_domains:\n  - agents.example.com\nrequired_tags:\n  - \"#ai-agent\"\n";

export const STATUS_PASS_JSON = "{\n  \"agent\": \"claude-code\",\n  \"date_et\": \"2026-12-14T11:30:00-05:00\",\n  \"end_state\": \"DONE\",\n  \"summary\": \"Shipped agent self-check gates v1: three contracts, the agent_gate.py CLI, tests and the /try page.\",\n  \"open_items\": [\n    {\"text\": \"Wire the CLI into the nightly agent loop\", \"owner\": \"platform-team\"}\n  ],\n  \"waiting_on\": \"none\"\n}\n";

export const STATUS_FAIL_JSON = "{\n  \"agent\": \"claude-code\",\n  \"date_et\": \"2026-12-13T08:00:00Z\",\n  \"end_state\": \"WIP\",\n  \"summary\": \"\",\n  \"open_items\": [\n    {\"text\": \"Finish the dashboard page\"}\n  ]\n}\n";

export const DONE_PASS_JSON = "{\n  \"claim\": \"Added a rate limit to the /egress endpoint\",\n  \"agent\": \"claude-code\",\n  \"evidence\": {\n    \"repo\": \"nightmoose/contractgate\",\n    \"commit_sha\": \"58384e8dcad85d541ead2122c110db0c082c0844\",\n    \"branch\": \"feat/egress-rate-limit\",\n    \"url\": \"https://github.com/nightmoose/contractgate/commit/58384e8dcad85d541ead2122c110db0c082c0844\",\n    \"test_command\": \"cargo test egress_rate_limit\",\n    \"test_result\": \"passed\",\n    \"tests_passed\": 12,\n    \"tests_total\": 12\n  }\n}\n";

export const DONE_FAIL_JSON = "{\n  \"claim\": \"Added a rate limit to the /egress endpoint\",\n  \"agent\": \"claude-code\",\n  \"evidence\": {\n    \"repo\": \"nightmoose contractgate\",\n    \"commit_sha\": \"dead\",\n    \"branch\": \"feat/egress-rate-limit\",\n    \"test_command\": \"cargo test egress_rate_limit\",\n    \"test_result\": \"passed\",\n    \"tests_passed\": 37,\n    \"tests_total\": 12\n  }\n}\n";

export const ACTION_PASS_JSON = "{\n  \"channel\": \"x\",\n  \"text\": \"Shipped agent self-check gates: a mechanical gate for agent status reports, done-claims and outgoing posts. #ai-agent\",\n  \"required_tags\": [\"#ai-agent\"],\n  \"from\": \"agent@agents.example.com\"\n}\n";

export const ACTION_FAIL_JSON = "{\n  \"channel\": \"x\",\n  \"text\": \"Huge news: we just shipped the biggest update in our company's history and you will not believe how much better everything is now that it has landed, so go check it out immediately and see for yourself right now, today, at this very moment, without delay, at https://example.com/launch\",\n  \"required_tags\": [],\n  \"from\": \"agent@unapproved-sender.example\"\n}\n";

export const STATE_MD_SAMPLE = "Agent: claude-code\n\n# Project STATE\n\n## Kickoff (2026-12-10, 9:00 AM ET)\n\nEnd state: UNFINISHED\nSummary: First pass on the CLI, no tests yet.\nOpen items:\n- Add tests (owner: claude-code)\n\n## Wrap-up (2026-12-14, 11:50 AM ET)\n\nEnd state: DONE\nSummary: Shipped agent self-check gates v1: three contracts, the agent_gate.py CLI, tests and the /try page.\nOpen items:\n- Wire the CLI into the nightly agent loop (owner: platform-team)\n- Add a Rust-side catalog test once the contracts stabilize (owner: claude-code)\nWaiting on: none\n";

export const POLICY = {
  allowedSenderDomains: ["agents.example.com"],
  requiredTags: ["#ai-agent"],
};

// ---------------------------------------------------------------------------
// X (Twitter) weighted length — mirrors x_weighted_length() in agent_gate.py
// ---------------------------------------------------------------------------

const URL_RE = /https?:\/\/\S+/g;
export const X_URL_WEIGHT = 23;
export const X_MAX_WEIGHTED_LENGTH = 280;

export function xWeightedLength(text: string): number {
  const urls = text.match(URL_RE) ?? [];
  const stripped = text.replace(URL_RE, "");
  return stripped.length + X_URL_WEIGHT * urls.length;
}

// ---------------------------------------------------------------------------
// Markdown STATE.md status block parsing — mirrors parse_markdown_status()
// ---------------------------------------------------------------------------

export interface ParsedOpenItem {
  text: string;
  owner?: string;
}

export interface ParsedStatus {
  agent?: string;
  date_et: string;
  end_state?: string;
  summary?: string;
  open_items: ParsedOpenItem[];
  waiting_on?: string;
}

function usEasternOffset(dateStr: string): "-04:00" | "-05:00" {
  const [year, month, day] = dateStr.split("-").map(Number);
  const dt = Date.UTC(year, month - 1, day);

  function nthSunday(y: number, m: number, n: number): number {
    const firstOfMonth = new Date(Date.UTC(y, m - 1, 1));
    const firstSunday = 1 + ((7 - firstOfMonth.getUTCDay()) % 7);
    return Date.UTC(y, m - 1, firstSunday + 7 * (n - 1));
  }

  const dstStart = nthSunday(year, 3, 2);
  const dstEnd = nthSunday(year, 11, 1);
  return dt >= dstStart && dt < dstEnd ? "-04:00" : "-05:00";
}

const HEADING_RE = /^##[ \t]+(.*)$/gm;
const END_STATE_RE = /^\s*[*_]{0,2}(end state|status)[*_]{0,2}\s*:/im;
const BLOCK_DATE_RE = /\((\d{4}-\d{2}-\d{2}),\s*(\d{1,2}):(\d{2})\s*(AM|PM)\s*ET\)/i;
const HEADING_STATE_RE =
  /^(?:[*_]{0,2})(?:end state|status)(?:[*_]{0,2})\s+\(\d{4}-\d{2}-\d{2},\s*\d{1,2}:\d{2}\s*(?:AM|PM)\s*ET\)\s*:\s*(CANNOT FINISH|UNFINISHED|DONE)\b(.*)$/i;
const KV_RE = /^\s*[*_]{0,2}(end state|status|summary|waiting on)[*_]{0,2}\s*:\s*(.+?)\s*$/gim;
const OPEN_ITEMS_HEADER_RE = /^\s*[*_]{0,2}open items[*_]{0,2}\s*:?\s*$/i;
const BULLET_RE = /^\s*[-*]\s+(.+?)\s*(?:\(owner:\s*(.+?)\))?\s*$/i;
const AGENT_RE = /^\s*[#*_]{0,2}agent[*_]{0,2}\s*:\s*(.+?)\s*$/im;

function headingNote(rest: string): string | undefined {
  let text = rest.trim().replace(/^[*_]+|[*_]+$/g, "");
  if (!text) return undefined;
  if (text.startsWith("(") && text.endsWith(")") && text.indexOf("(") === text.lastIndexOf("(")) {
    text = text.slice(1, -1).trim();
  } else {
    text = text.replace(/^[—–:\-]+\s*/, "").trim();
  }
  return text || undefined;
}

/** RFC 3339 timestamp in US Eastern, for a status example that must stay inside the 24h freshness window. */
export function currentDateEt(now = new Date()): string {
  const parts = new Intl.DateTimeFormat("en-US", {
    timeZone: "America/New_York",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hourCycle: "h23",
  }).formatToParts(now);
  const get = (type: string) => parts.find((p) => p.type === type)?.value ?? "00";
  let hour = get("hour");
  if (hour === "24") hour = "00";
  const date = `${get("year")}-${get("month")}-${get("day")}`;
  return `${date}T${hour}:${get("minute")}:${get("second")}${usEasternOffset(date)}`;
}

/** Heading clock, `YYYY-MM-DD, H:MM AM/PM ET`, for the same instant `currentDateEt` describes. */
export function formatHeadingDate(now = new Date()): string {
  const parts = new Intl.DateTimeFormat("en-US", {
    timeZone: "America/New_York",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "numeric",
    minute: "2-digit",
    hour12: true,
  }).formatToParts(now);
  const get = (type: string) => parts.find((p) => p.type === type)?.value ?? "";
  const ampm = get("dayPeriod").toUpperCase() === "PM" ? "PM" : "AM";
  return `${get("year")}-${get("month")}-${get("day")}, ${get("hour")}:${get("minute")} ${ampm} ET`;
}

/** Rewrite `date_et` so a stored passing sample stays fresh against the live clock. */
export function withCurrentStatusTimestamp(json: string, now = new Date()): string {
  return json.replace(/"date_et":\s*"[^"]+"/, `"date_et": "${currentDateEt(now)}"`);
}

/** Rewrite the last heading clock so a markdown sample stays inside the freshness window. */
export function withCurrentMarkdownDate(markdown: string, now = new Date()): string {
  const re = /\(\d{4}-\d{2}-\d{2},\s*\d{1,2}:\d{2}\s*(?:AM|PM)\s*ET\)/gi;
  const matches = [...markdown.matchAll(re)];
  if (matches.length === 0) return markdown;
  const last = matches[matches.length - 1];
  const i = last.index ?? 0;
  return markdown.slice(0, i) + `(${formatHeadingDate(now)})` + markdown.slice(i + last[0].length);
}

/** Same shape and rules as `parse_markdown_status()` in agent_gate.py. */
export function parseMarkdownStatus(text: string, agentOverride?: string): ParsedStatus {
  const matches = [...text.matchAll(HEADING_RE)];
  if (matches.length === 0) {
    throw new Error("no '## ' heading found; expected a STATE.md-shaped status block");
  }
  let chosenBody: string | null = null;
  let chosenHeading: string | null = null;
  for (let i = 0; i < matches.length; i++) {
    const start = matches[i].index! + matches[i][0].length;
    const end = i + 1 < matches.length ? matches[i + 1].index! : text.length;
    const body = text.slice(start, end);
    const headingText = matches[i][1].trim();
    if (HEADING_STATE_RE.test(headingText) || END_STATE_RE.test(body)) {
      chosenBody = body;
      chosenHeading = headingText;
    }
  }
  if (chosenBody === null || chosenHeading === null) {
    throw new Error(
      "no '## ' block has an 'End state:' line or an 'END STATE (YYYY-MM-DD, H:MM AM/PM ET): STATE' heading",
    );
  }

  const dateMatch = BLOCK_DATE_RE.exec(chosenHeading);
  if (!dateMatch) {
    throw new Error(`heading ${JSON.stringify(chosenHeading)} has no '(YYYY-MM-DD, H:MM AM/PM ET)' date`);
  }
  const [, dateS, hourS, minuteS, ampm] = dateMatch;
  let hour = Number(hourS) % 12;
  if (ampm.toUpperCase() === "PM") hour += 12;
  const dateEt = `${dateS}T${String(hour).padStart(2, "0")}:${minuteS}:00${usEasternOffset(dateS)}`;

  let endState: string | undefined;
  let summary: string | undefined;
  let waitingOn: string | undefined;
  for (const kv of chosenBody.matchAll(KV_RE)) {
    const key = kv[1].toLowerCase();
    const value = kv[2].trim();
    if (key === "end state" || key === "status") endState = value;
    else if (key === "summary") summary = value;
    else if (key === "waiting on") waitingOn = value;
  }

  const headingState = HEADING_STATE_RE.exec(chosenHeading);
  if (headingState) {
    if (endState === undefined) endState = headingState[1].toUpperCase();
    if (summary === undefined) summary = headingNote(headingState[2] ?? "");
  }

  const lines = chosenBody.split("\n");
  const hasItemsHeader = lines.some((line) => OPEN_ITEMS_HEADER_RE.test(line));
  const looseBullets = headingState !== null && !hasItemsHeader;

  const openItems: ParsedOpenItem[] = [];
  let inItems = looseBullets;
  for (const line of lines) {
    if (OPEN_ITEMS_HEADER_RE.test(line)) {
      inItems = true;
      continue;
    }
    if (!inItems) continue;
    if (line.trim() === "") continue;
    const bullet = BULLET_RE.exec(line);
    if (!bullet) {
      if (looseBullets) continue;
      inItems = false;
      continue;
    }
    const item: ParsedOpenItem = { text: bullet[1] };
    if (bullet[2]) item.owner = bullet[2];
    openItems.push(item);
  }

  let agent = agentOverride;
  if (agent === undefined) {
    const agentMatch = AGENT_RE.exec(text);
    if (agentMatch) agent = agentMatch[1];
  }

  const status: ParsedStatus = { date_et: dateEt, open_items: openItems };
  if (agent !== undefined) status.agent = agent;
  if (endState !== undefined) status.end_state = endState;
  if (summary !== undefined) status.summary = summary;
  if (waitingOn !== undefined) status.waiting_on = waitingOn;
  return status;
}

// ---------------------------------------------------------------------------
// Policy checks for the outgoing-post tab — mirrors _check_action_policy()
// ---------------------------------------------------------------------------

export interface PolicyViolation {
  field: string;
  kind: string;
  message: string;
}

export function checkActionPolicy(event: {
  channel?: unknown;
  text?: unknown;
  required_tags?: unknown;
  from?: unknown;
}): PolicyViolation[] {
  const violations: PolicyViolation[] = [];
  const text = typeof event.text === "string" ? event.text : "";

  if (event.channel === "x") {
    const length = xWeightedLength(text);
    if (length > X_MAX_WEIGHTED_LENGTH) {
      violations.push({
        field: "text",
        kind: "policy_violation",
        message: `X post is ${length} weighted characters, over the ${X_MAX_WEIGHTED_LENGTH} limit (URLs count as ${X_URL_WEIGHT})`,
      });
    }
  }

  const present = new Set(Array.isArray(event.required_tags) ? event.required_tags : []);
  const missing = POLICY.requiredTags.filter((t) => !present.has(t));
  if (missing.length > 0) {
    violations.push({
      field: "required_tags",
      kind: "policy_violation",
      message: `missing required tag(s): ${missing.join(", ")}`,
    });
  }

  const sender = typeof event.from === "string" ? event.from : "";
  const domain = sender.includes("@") ? sender.split("@").pop()!.toLowerCase() : sender.toLowerCase();
  const allowed = new Set(POLICY.allowedSenderDomains.map((d) => d.toLowerCase()));
  if (allowed.size > 0 && !allowed.has(domain)) {
    violations.push({
      field: "from",
      kind: "policy_violation",
      message: `sender domain '${domain}' is not in the allowed sender list`,
    });
  }
  return violations;
}
