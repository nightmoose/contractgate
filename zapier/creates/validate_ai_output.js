const { baseUrl } = require("../lib/base_url");
const { resolveContractId } = require("../lib/contracts");
const { asBool, summarize } = require("../lib/record");
const { parseAiOutput } = require("../lib/ai_output");

const SAMPLE = {
  passed: true,
  contract_id: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
  contract_version: "1.0.0",
  violation_count: 0,
  violations_summary: "",
  repair_instructions: "",
  payload: { summary: "Refund approved.", amount: 42.5 },
  ai_output_parsed: { summary: "Refund approved.", amount: 42.5 },
  disposition: "fail",
  dry_run: false,
  quarantined: 0,
};

const NOT_ONE_OBJECT_REPAIR =
  "The previous response was not one JSON object. Return ONLY one JSON object that matches the contract. No prose and no markdown fence.";

function errorMessage(body, status) {
  if (body && typeof body.detail === "string" && body.detail) return body.detail;
  if (body && typeof body.error === "string" && body.error) return body.error;
  return `DataContractGate returned HTTP ${status}.`;
}

function asJson(response) {
  const data = response.data;
  if (data && typeof data === "object") return data;
  if (typeof data === "string" && data) {
    try {
      return JSON.parse(data);
    } catch {
      return { detail: data };
    }
  }
  return {};
}

// Repair prompt style from sdks/aischemagate/typescript/src/ai.ts defaultRepairPrompt.
function buildRepairInstructions(violations) {
  const lines = [
    "The previous JSON failed semantic contract validation. Fix every violation and return ONLY the corrected JSON object. No prose and no markdown fence.",
  ];
  for (const v of violations) {
    const field = (v && v.field) || "output";
    const kind = (v && v.kind) || "violation";
    const message = (v && v.message) || "failed validation";
    let line = `- field '${field}' (${kind}): ${message}`;
    if (v && v.suggestion) line += ` Suggestion: ${v.suggestion}`;
    lines.push(line);
  }
  return lines.join("\n");
}

// summarize() (lib/record) only reads field/message; fold the suggestion in
// there so one line still covers it.
function withSuggestion(violations) {
  return violations.map((v) =>
    v && v.suggestion ? { ...v, message: `${v.message} (${v.suggestion})` } : v,
  );
}

function invalidOutputFailure(contractId, disposition, dryRun, reason) {
  return {
    passed: false,
    contract_id: contractId,
    contract_version: null,
    violation_count: 1,
    violations_summary: reason,
    repair_instructions: NOT_ONE_OBJECT_REPAIR,
    payload: null,
    ai_output_parsed: null,
    disposition,
    dry_run: dryRun,
    quarantined: 0,
  };
}

function haltOrReturn(z, shaped, haltOnFailure) {
  if (!shaped.passed && haltOnFailure) {
    // HaltedError stops the Zap without counting as an error that turns the
    // Zap off, same as validate_record.
    throw new z.errors.HaltedError(
      `AI output rejected by the contract. ${shaped.violations_summary || "See the contract."} Map Repair Instructions into a follow-up AI step to retry it.`,
    );
  }
  return shaped;
}

const perform = async (z, bundle) => {
  // "Test step" in the Zap editor validates for real, as a dry run, and
  // never halts, same as validate_record.
  const editorTest = Boolean(bundle.meta && bundle.meta.isLoadingSample);

  if (!bundle.inputData.contract_id) {
    throw new z.errors.Error("Pick a contract.", "MissingContract", 400);
  }

  const dryRun = editorTest || asBool(bundle.inputData.dry_run, false);
  const haltOnFailure = !editorTest && asBool(bundle.inputData.halt_on_failure, true);
  const disposition = ["block", "fail", "tag"].includes(bundle.inputData.disposition)
    ? bundle.inputData.disposition
    : "fail";
  const version = bundle.inputData.version ? String(bundle.inputData.version).trim() : "";

  const { parsed, error } = parseAiOutput(bundle.inputData.ai_output);
  if (error) {
    // Not one JSON object: a validation failure the gateway never sees.
    const shaped = invalidOutputFailure(
      String(bundle.inputData.contract_id),
      disposition,
      dryRun,
      error,
    );
    return haltOrReturn(z, shaped, haltOnFailure);
  }

  const contractId = await resolveContractId(z, bundle, bundle.inputData.contract_id);

  const params = new URLSearchParams();
  params.set("disposition", disposition);
  if (dryRun) params.set("dry_run", "true");
  const url = `${baseUrl(bundle.authData)}/egress/${encodeURIComponent(contractId)}?${params.toString()}`;

  const headers = { "Content-Type": "application/json" };
  if (version) headers["X-Contract-Version"] = version;

  const response = await z.request({
    method: "POST",
    url,
    body: parsed,
    headers,
    skipThrowForStatus: true,
  });

  const body = asJson(response);
  if (body && body.error === "plan_required") {
    const message = typeof body.message === "string" && body.message
      ? body.message
      : errorMessage(body, response.status);
    throw new z.errors.Error(message, "PlanRequired", response.status);
  }

  if (response.status === 401 || response.status === 403) {
    throw new z.errors.ExpiredAuthError(
      "DataContractGate rejected this API key. Create a key at https://app.datacontractgate.com/account and reconnect.",
    );
  }
  if (response.status === 429) {
    const Retry = z.errors.ThrottledError;
    if (typeof Retry === "function") {
      throw new Retry("DataContractGate rate limit hit. Zapier will retry this task.", 2);
    }
    throw new z.errors.Error(
      "DataContractGate rate limit hit. Zapier will retry this task.",
      "RateLimit",
      429,
    );
  }
  if (response.status === 409) {
    throw new z.errors.Error(
      "This contract has no stable version yet. In DataContractGate, open the contract and deploy a version to stable, or put a draft version number in Contract Version.",
      "NoStableVersion",
      409,
    );
  }
  if (response.status !== 200 && response.status !== 207 && response.status !== 422) {
    throw new z.errors.Error(errorMessage(body, response.status), "ContractGateError", response.status);
  }

  const outcome = Array.isArray(body.outcomes) ? body.outcomes[0] : null;
  if (!outcome) {
    throw new z.errors.Error(errorMessage(body, response.status), "ContractGateError", response.status);
  }

  const passed = outcome.passed === true;
  const violations = Array.isArray(outcome.violations) ? outcome.violations : [];
  const violationsSummary = summarize(withSuggestion(violations));
  const resolvedDryRun = body.dry_run === true;

  const shaped = {
    passed,
    contract_id: contractId,
    contract_version: body.resolved_version || null,
    violation_count: violations.length,
    violations_summary: violationsSummary,
    repair_instructions: passed ? "" : buildRepairInstructions(violations),
    // Null on failure, whatever the disposition, so a later step cannot
    // write the rejected output by mapping Payload.
    payload: passed && Array.isArray(body.payload) && body.payload.length > 0 ? body.payload[0] : null,
    ai_output_parsed: parsed,
    disposition: typeof body.disposition === "string" ? body.disposition : disposition,
    dry_run: resolvedDryRun,
    quarantined: resolvedDryRun ? 0 : typeof body.quarantined === "number" ? body.quarantined : 0,
  };

  return haltOrReturn(z, shaped, haltOnFailure);
};

module.exports = {
  key: "validate_ai_output",
  noun: "AI Output",
  display: {
    label: "Validate AI Output",
    description:
      "Checks one LLM step's JSON output against a contract before it ships. A failing output does not pass through; map Repair Instructions into a follow-up AI step to retry.",
  },
  operation: {
    cleanInputData: false,
    perform,
    inputFields: [
      {
        key: "contract_id",
        label: "Contract",
        required: true,
        dynamic: "contract.id.name",
        helpText:
          "The contract this AI output has to satisfy, listed from the API key. A contract needs a stable version: deploy one in DataContractGate first.",
      },
      {
        key: "ai_output",
        label: "AI Output",
        type: "text",
        required: true,
        helpText:
          "The AI step's raw output: one JSON object, as text. A markdown code fence around it (with or without a json tag) is stripped automatically. Map the model's text output directly here.",
      },
      {
        key: "version",
        label: "Contract Version",
        type: "string",
        required: false,
        helpText: "Leave blank to use the latest stable version.",
      },
      {
        key: "disposition",
        label: "On failure",
        choices: ["block", "fail", "tag"],
        default: "fail",
        required: false,
        helpText:
          "Fail (default) rejects the whole call when the output fails — right for one AI output, since a failing output must not ship. Block and Tag matter for multi-record batches; here, Payload is still null on any failure regardless of which you pick.",
      },
      {
        key: "halt_on_failure",
        label: "Stop the Zap when the output fails",
        type: "boolean",
        required: false,
        default: "true",
        helpText:
          "On by default. Turn off only if a later Path or Filter should handle the failure, or if a follow-up AI step should retry using Repair Instructions.",
      },
      {
        key: "dry_run",
        label: "Dry run",
        type: "boolean",
        required: false,
        default: "false",
        helpText: "Check the output without writing an audit row, a quarantine row, or usage.",
      },
    ],
    // Shown in the editor before a test runs and to Zapier's sample consumers.
    sample: SAMPLE,
    outputFields: [
      { key: "passed", label: "Passed", type: "boolean" },
      { key: "contract_id", label: "Contract ID" },
      { key: "contract_version", label: "Contract Version" },
      { key: "violation_count", label: "Violation Count", type: "integer" },
      { key: "violations_summary", label: "Violations" },
      { key: "repair_instructions", label: "Repair Instructions" },
      { key: "payload", label: "Payload", dict: true },
      { key: "ai_output_parsed", label: "AI Output (parsed)", dict: true },
      { key: "disposition", label: "Disposition" },
      { key: "dry_run", label: "Dry Run", type: "boolean" },
      { key: "quarantined", label: "Quarantined Count", type: "integer" },
    ],
  },
};
