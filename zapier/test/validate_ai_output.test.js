const test = require("node:test");
const assert = require("node:assert/strict");
const nock = require("nock");
const zapier = require("zapier-platform-core");
const App = require("../index");

const appTester = zapier.createAppTester(App);
const BASE = "https://app.datacontractgate.com";
const CONTRACT = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";

function bundle(inputData) {
  return {
    authData: { api_key: "cg_live_test" },
    inputData,
  };
}

function passBody(output, overrides) {
  return {
    total: 1,
    passed: 1,
    failed: 0,
    quarantined: 0,
    dropped: 0,
    on_fail_mode: "quarantine",
    dry_run: false,
    disposition: "fail",
    egress_leakage_mode: "off",
    resolved_version: "1.0.0",
    payload: [output],
    outcomes: [
      {
        index: 0,
        passed: true,
        violations: [],
        validation_us: 12,
        action: "included",
      },
    ],
    ...overrides,
  };
}

function failBody(violations, overrides) {
  return {
    total: 1,
    passed: 0,
    failed: 1,
    quarantined: 1,
    dropped: 0,
    on_fail_mode: "quarantine",
    dry_run: false,
    disposition: "fail",
    egress_leakage_mode: "off",
    resolved_version: "1.0.0",
    payload: [],
    outcomes: [
      {
        index: 0,
        passed: false,
        violations,
        validation_us: 12,
        action: "rejected",
      },
    ],
    ...overrides,
  };
}

test.afterEach(() => {
  nock.cleanAll();
});

test("a passing plain JSON output returns the payload and does not halt", async () => {
  const output = { summary: "ok", score: 0.9 };
  const scope = nock(BASE, { reqheaders: { "x-api-key": "cg_live_test" } })
    .post(`/egress/${CONTRACT}?disposition=fail`, output)
    .reply(200, passBody(output));

  const result = await appTester(
    App.creates.validate_ai_output.operation.perform,
    bundle({ contract_id: CONTRACT, ai_output: JSON.stringify(output) }),
  );

  assert.equal(scope.isDone(), true);
  assert.equal(result.passed, true);
  assert.deepEqual(result.payload, output);
  assert.deepEqual(result.ai_output_parsed, output);
  assert.equal(result.contract_version, "1.0.0");
  assert.equal(result.repair_instructions, "");
  assert.equal(result.quarantined, 0);
});

test("a ```json fenced output is stripped before it is sent", async () => {
  const output = { summary: "ok" };
  const scope = nock(BASE)
    .post(`/egress/${CONTRACT}?disposition=fail`, output)
    .reply(200, passBody(output));

  const fenced = "```json\n" + JSON.stringify(output) + "\n```";
  const result = await appTester(
    App.creates.validate_ai_output.operation.perform,
    bundle({ contract_id: CONTRACT, ai_output: fenced }),
  );

  assert.equal(scope.isDone(), true);
  assert.equal(result.passed, true);
});

test("a bare ``` fenced output (no json tag) is stripped before it is sent", async () => {
  const output = { summary: "ok" };
  const scope = nock(BASE)
    .post(`/egress/${CONTRACT}?disposition=fail`, output)
    .reply(200, passBody(output));

  const fenced = "```\n" + JSON.stringify(output) + "\n```";
  const result = await appTester(
    App.creates.validate_ai_output.operation.perform,
    bundle({ contract_id: CONTRACT, ai_output: fenced }),
  );

  assert.equal(scope.isDone(), true);
  assert.equal(result.passed, true);
});

test("an object input (not a string) is accepted as-is", async () => {
  const output = { summary: "ok" };
  const scope = nock(BASE)
    .post(`/egress/${CONTRACT}?disposition=fail`, output)
    .reply(200, passBody(output));

  const result = await appTester(
    App.creates.validate_ai_output.operation.perform,
    bundle({ contract_id: CONTRACT, ai_output: output }),
  );

  assert.equal(scope.isDone(), true);
  assert.equal(result.passed, true);
});

test("a 422 failure halts the Zap with field and repair instructions", async () => {
  const output = { summary: "" };
  nock(BASE)
    .post(`/egress/${CONTRACT}?disposition=fail`, output)
    .reply(
      422,
      failBody([
        { field: "summary", message: "must not be empty", kind: "pattern_mismatch" },
      ]),
    );

  await assert.rejects(
    () =>
      appTester(
        App.creates.validate_ai_output.operation.perform,
        bundle({ contract_id: CONTRACT, ai_output: JSON.stringify(output) }),
      ),
    (err) => {
      assert.equal(err.name, "HaltedError");
      assert.match(err.message, /summary/);
      return true;
    },
  );
});

test("halt off returns the failure with a null payload and repair instructions", async () => {
  const output = { summary: "" };
  nock(BASE)
    .post(`/egress/${CONTRACT}?disposition=fail`, output)
    .reply(
      422,
      failBody([
        { field: "summary", message: "must not be empty", kind: "pattern_mismatch", suggestion: "Provide a non-empty summary." },
      ]),
    );

  const result = await appTester(
    App.creates.validate_ai_output.operation.perform,
    bundle({
      contract_id: CONTRACT,
      ai_output: JSON.stringify(output),
      halt_on_failure: "false",
    }),
  );

  assert.equal(result.passed, false);
  assert.equal(result.payload, null);
  assert.match(result.violations_summary, /summary: must not be empty/);
  assert.match(result.repair_instructions, /summary/);
  assert.match(result.repair_instructions, /No prose and no markdown fence/);
});

test("invalid JSON is handled without calling the gateway", async () => {
  const scope = nock(BASE).post(`/egress/${CONTRACT}?disposition=fail`).reply(200, {});

  const result = await appTester(
    App.creates.validate_ai_output.operation.perform,
    bundle({
      contract_id: CONTRACT,
      ai_output: "not json at all",
      halt_on_failure: "false",
    }),
  );

  assert.equal(scope.isDone(), false);
  assert.equal(result.passed, false);
  assert.equal(result.payload, null);
  assert.equal(result.ai_output_parsed, null);
  assert.equal(result.violation_count, 1);
  assert.match(result.violations_summary, /not valid JSON/);
  assert.match(result.repair_instructions, /one JSON object/);
});

test("invalid JSON halts the Zap when halt_on_failure is on", async () => {
  await assert.rejects(
    () =>
      appTester(
        App.creates.validate_ai_output.operation.perform,
        bundle({ contract_id: CONTRACT, ai_output: "" }),
      ),
    (err) => {
      assert.equal(err.name, "HaltedError");
      assert.match(err.message, /empty/);
      return true;
    },
  );
});

test("the editor's Test step calls the gateway as a dry run and never halts", async () => {
  const output = { summary: "" };
  const scope = nock(BASE)
    .post(`/egress/${CONTRACT}?disposition=fail&dry_run=true`, output)
    .reply(422, failBody([{ field: "summary", message: "must not be empty" }], { dry_run: true, quarantined: 0 }));

  const result = await appTester(App.creates.validate_ai_output.operation.perform, {
    authData: { api_key: "cg_live_test" },
    inputData: { contract_id: CONTRACT, ai_output: JSON.stringify(output) },
    meta: { isLoadingSample: true },
  });

  assert.equal(scope.isDone(), true);
  assert.equal(result.passed, false);
  assert.equal(result.dry_run, true);
  assert.equal(result.payload, null);
  assert.equal(result.quarantined, 0);
});

test("the contract version is sent as a header, not a query param", async () => {
  const output = { summary: "ok" };
  const scope = nock(BASE, { reqheaders: { "x-contract-version": "2.0.0" } })
    .post(`/egress/${CONTRACT}?disposition=fail`, output)
    .reply(200, passBody(output, { resolved_version: "2.0.0" }));

  const result = await appTester(
    App.creates.validate_ai_output.operation.perform,
    bundle({ contract_id: CONTRACT, ai_output: JSON.stringify(output), version: "2.0.0" }),
  );

  assert.equal(scope.isDone(), true);
  assert.equal(result.contract_version, "2.0.0");
});

test("dry_run is sent as a query param when turned on explicitly", async () => {
  const output = { summary: "ok" };
  const scope = nock(BASE)
    .post(`/egress/${CONTRACT}?disposition=fail&dry_run=true`, output)
    .reply(200, passBody(output, { dry_run: true }));

  const result = await appTester(
    App.creates.validate_ai_output.operation.perform,
    bundle({ contract_id: CONTRACT, ai_output: JSON.stringify(output), dry_run: "true" }),
  );

  assert.equal(scope.isDone(), true);
  assert.equal(result.dry_run, true);
});

test("an expired API key asks the user to reconnect", async () => {
  nock(BASE).post(`/egress/${CONTRACT}?disposition=fail`).reply(401, { error: "unauthorized" });

  await assert.rejects(
    () =>
      appTester(
        App.creates.validate_ai_output.operation.perform,
        bundle({ contract_id: CONTRACT, ai_output: { a: 1 } }),
      ),
    (err) => {
      assert.equal(err.name, "ExpiredAuthError");
      return true;
    },
  );
});

test("a contract with no stable version says to deploy one", async () => {
  nock(BASE)
    .post(`/egress/${CONTRACT}?disposition=fail`)
    .reply(409, { error: `Contract ${CONTRACT} has no stable version yet`, status: 409 });

  await assert.rejects(
    () =>
      appTester(
        App.creates.validate_ai_output.operation.perform,
        bundle({ contract_id: CONTRACT, ai_output: { a: 1 } }),
      ),
    /deploy a version to stable/,
  );
});

test("payload stays null on failure even when disposition is tag", async () => {
  const output = { summary: "" };
  nock(BASE)
    .post(`/egress/${CONTRACT}?disposition=tag`, output)
    .reply(
      207,
      failBody([{ field: "summary", message: "must not be empty" }], {
        disposition: "tag",
        // Tag mode ships the record regardless of outcome.
        payload: [{ summary: "", _tagged: true }],
      }),
    );

  const result = await appTester(
    App.creates.validate_ai_output.operation.perform,
    bundle({
      contract_id: CONTRACT,
      ai_output: JSON.stringify(output),
      disposition: "tag",
      halt_on_failure: "false",
    }),
  );

  assert.equal(result.passed, false);
  assert.equal(result.payload, null);
  assert.equal(result.disposition, "tag");
});

test("the request URL path and body match the egress contract", async () => {
  const output = { a: 1, b: "two" };
  const scope = nock(BASE)
    .post(`/egress/${CONTRACT}?disposition=fail`, (body) => {
      assert.deepEqual(body, output);
      return true;
    })
    .reply(200, passBody(output));

  await appTester(
    App.creates.validate_ai_output.operation.perform,
    bundle({ contract_id: CONTRACT, ai_output: JSON.stringify(output) }),
  );
  assert.equal(scope.isDone(), true);
});
