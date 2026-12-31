import assert from "node:assert/strict";
import test from "node:test";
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
