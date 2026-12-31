import assert from "node:assert/strict";
import test from "node:test";
import { mkdtempSync, writeFileSync, chmodSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import { resolveScriptApiBase, buildFirstKeyScript } from "./first-key-script";

test("resolveScriptApiBase uses the dashboard's own API URL when set", () => {
  assert.equal(
    resolveScriptApiBase("https://api-staging.datacontractgate.com"),
    "https://api-staging.datacontractgate.com"
  );
});

test("resolveScriptApiBase strips a trailing slash", () => {
  assert.equal(
    resolveScriptApiBase("https://api-staging.datacontractgate.com/"),
    "https://api-staging.datacontractgate.com"
  );
});

test("resolveScriptApiBase falls back to the production API when unset", () => {
  assert.equal(resolveScriptApiBase(undefined), "https://api.datacontractgate.com");
  assert.equal(resolveScriptApiBase(null), "https://api.datacontractgate.com");
  assert.equal(resolveScriptApiBase("   "), "https://api.datacontractgate.com");
});

test("buildFirstKeyScript (DataContractGate) deploys then calls /v1/ingest with dry_run", () => {
  const script = buildFirstKeyScript({
    apiBase: "https://api.datacontractgate.com",
    brand: "dcg",
    rawKey: "cg_live_deadbeef00112233445566778899aabbccddeeff00112233",
  });
  assert.match(script, /KEY="cg_live_deadbeef00112233445566778899aabbccddeeff00112233"/);
  assert.match(script, /curl -sS --fail -X POST "\$API\/contracts\/deploy"/);
  assert.match(script, /curl -sS -X POST "\$API\/v1\/ingest\/\$CID\?dry_run=true"/);
  assert.match(script, /set -euo pipefail/);
  assert.doesNotMatch(script, /\/egress\//);
});

test("buildFirstKeyScript (AISchemaGate) deploys then calls /egress with dry_run", () => {
  const script = buildFirstKeyScript({
    apiBase: "https://api.datacontractgate.com",
    brand: "aisg",
    rawKey: "cg_live_deadbeef00112233445566778899aabbccddeeff00112233",
  });
  assert.match(script, /curl -sS -X POST "\$API\/egress\/\$CID\?dry_run=true"/);
  assert.doesNotMatch(script, /\/v1\/ingest\//);
});

test("buildFirstKeyScript strips a trailing slash from apiBase", () => {
  const script = buildFirstKeyScript({
    apiBase: "https://api.datacontractgate.com/",
    brand: "dcg",
    rawKey: "cg_live_deadbeef00112233445566778899aabbccddeeff00112233",
  });
  assert.match(script, /API="https:\/\/api\.datacontractgate\.com"/);
});

test("buildFirstKeyScript embeds valid-looking YAML (no unescaped quotes breaking the JSON body)", () => {
  const script = buildFirstKeyScript({
    apiBase: "https://api.datacontractgate.com",
    brand: "dcg",
    rawKey: "cg_live_deadbeef00112233445566778899aabbccddeeff00112233",
  });
  const match = script.match(/-d '(\{"name":"starter-events".*?\})' \\/);
  assert.ok(match, "expected a deploy -d payload in the script");
  const parsed = JSON.parse(match![1]);
  assert.equal(parsed.name, "starter-events");
  assert.match(parsed.yaml_content, /name: "starter-events"/);
});

test("buildFirstKeyScript wraps the body in a quoted bash heredoc", () => {
  const script = buildFirstKeyScript({
    apiBase: "https://api.datacontractgate.com",
    brand: "dcg",
    rawKey: "cg_live_deadbeef00112233445566778899aabbccddeeff00112233",
  });
  const lines = script.split("\n");
  assert.equal(lines.find((l) => l.startsWith("bash <<")), "bash <<'CG_FIRST_KEY'");
  assert.equal(lines[lines.length - 1], "CG_FIRST_KEY");
  // No em dashes anywhere in the text the user reads and runs.
  assert.doesNotMatch(script, /—/);
});

// ── Pasted-script behavior, run for real in bash (and zsh, if present) ─────
//
// A fake `curl` on PATH stands in for the network: it inspects argv for
// "/contracts/deploy" vs the validate call and returns canned output, so the
// real generated script runs unmodified end to end.

function fakeBinDir(mode: "deploy-fails" | "deploy-succeeds"): { dir: string; logPath: string } {
  const dir = mkdtempSync(join(tmpdir(), "cg-first-key-test-"));
  const logPath = join(dir, "curl.log");
  writeFileSync(logPath, "");
  const deployBody =
    mode === "deploy-fails"
      ? '  echo "deploy failed" >&2\n  exit 22\n'
      : '  echo \'{"contract_id":"cid_test_123"}\'\n  exit 0\n';
  const fakeCurl = [
    "#!/usr/bin/env bash",
    `echo "$@" >> "${logPath}"`,
    'args="$*"',
    'if [[ "$args" == *"/contracts/deploy"* ]]; then',
    deployBody.trimEnd(),
    "fi",
    'if [[ "$args" == *"/v1/ingest/"* || "$args" == *"/egress/"* ]]; then',
    "  echo '{\"ok\":true}'",
    "  exit 0",
    "fi",
    "exit 1",
  ].join("\n");
  writeFileSync(join(dir, "curl"), fakeCurl);
  chmodSync(join(dir, "curl"), 0o755);
  return { dir, logPath };
}

/**
 * Feeds `script` plus a trailing `false` and a marker echo to a fresh shell
 * via stdin, exactly like pasting it into an interactive terminal. If the
 * script's `set -e`/`exit 1` leaked into the pasting shell (the bug this
 * fixes), the marker would never print and `false` would kill the session.
 */
function runPasted(shellBin: string, script: string, binDir: string) {
  const input = `${script}\nfalse\necho CG_TEST_STILL_ALIVE\n`;
  return spawnSync(shellBin, [], {
    input,
    encoding: "utf8",
    env: { ...process.env, PATH: `${binDir}:${process.env.PATH}` },
    timeout: 10_000,
  });
}

function shellAvailable(shellBin: string): boolean {
  return spawnSync(shellBin, ["-c", "true"]).status === 0;
}

for (const shellBin of ["bash", "zsh"]) {
  const available = shellAvailable(shellBin);

  test(`pasted script into ${shellBin}: deploy failure stops before validation, terminal survives`, { skip: !available }, () => {
    const { dir, logPath } = fakeBinDir("deploy-fails");
    try {
      const script = buildFirstKeyScript({
        apiBase: "https://api.test.invalid",
        brand: "dcg",
        rawKey: "cg_live_deadbeef00112233445566778899aabbccddeeff00112233",
      });
      const res = runPasted(shellBin, script, dir);
      // The pasting shell is alive afterwards and never adopted `set -e`.
      assert.match(res.stdout, /CG_TEST_STILL_ALIVE/);
      const calls = readFileSync(logPath, "utf8");
      assert.match(calls, /\/contracts\/deploy/);
      assert.doesNotMatch(calls, /\/v1\/ingest\//);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test(`pasted script into ${shellBin}: success deploys then validates, terminal survives`, { skip: !available }, () => {
    const { dir, logPath } = fakeBinDir("deploy-succeeds");
    try {
      const script = buildFirstKeyScript({
        apiBase: "https://api.test.invalid",
        brand: "dcg",
        rawKey: "cg_live_deadbeef00112233445566778899aabbccddeeff00112233",
      });
      const res = runPasted(shellBin, script, dir);
      assert.match(res.stdout, /Deployed contract: cid_test_123/);
      assert.match(res.stdout, /CG_TEST_STILL_ALIVE/);
      const calls = readFileSync(logPath, "utf8");
      assert.match(calls, /\/contracts\/deploy/);
      assert.match(calls, /\/v1\/ingest\//);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
}
