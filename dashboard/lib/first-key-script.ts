/**
 * Builds the one-shot "deploy and validate" terminal script shown by
 * FirstKeyPanel right after a signup key is issued.
 *
 * Pure string building only — no network, no browser APIs — so it can be
 * unit tested without mocking Next.js, Supabase, or fetch.
 */

import type { Brand } from "@/lib/brand";

const DEFAULT_PROD_API = "https://api.datacontractgate.com";

/**
 * The API base the *running dashboard* talks to (NEXT_PUBLIC_API_URL),
 * so the script matches whichever environment rendered the page: staging
 * dashboard -> staging API, production dashboard -> production API. Falls
 * back to the public production API only when the env var is unset.
 */
export function resolveScriptApiBase(envApiUrl: string | null | undefined): string {
  const trimmed = envApiUrl?.trim().replace(/\/+$/, "");
  return trimmed ? trimmed : DEFAULT_PROD_API;
}

interface BrandScriptConfig {
  contractName: string;
  yamlFieldName: string;
  yamlEnumField: string;
  enumValues: [string, string];
  validatePath: string;
  sampleFieldValue: string;
}

const BRAND_CONFIG: Record<Brand, BrandScriptConfig> = {
  dcg: {
    contractName: "starter-events",
    yamlFieldName: "event_id",
    yamlEnumField: "event_type",
    enumValues: ["signup", "purchase"],
    validatePath: "/v1/ingest",
    sampleFieldValue: "evt_001",
  },
  aisg: {
    contractName: "starter-llm-output",
    yamlFieldName: "response_id",
    yamlEnumField: "status",
    enumValues: ["ok", "error"],
    validatePath: "/egress",
    sampleFieldValue: "resp_001",
  },
};

function starterYaml(cfg: BrandScriptConfig): string {
  return (
    `version: \\"1.0\\"\\n` +
    `name: \\"${cfg.contractName}\\"\\n` +
    `ontology:\\n` +
    `  entities:\\n` +
    `    - name: ${cfg.yamlFieldName}\\n` +
    `      type: string\\n` +
    `      required: true\\n` +
    `    - name: ${cfg.yamlEnumField}\\n` +
    `      type: string\\n` +
    `      required: true\\n` +
    `      enum: [\\"${cfg.enumValues[0]}\\", \\"${cfg.enumValues[1]}\\"]\\n`
  );
}

/**
 * `rawKey` is embedded directly: this is shown once, right after the key
 * was issued, so the user can copy one block and run it. That is also why
 * the script warns about shell history instead of asking the user to paste
 * the key in separately.
 *
 * The body runs inside `bash <<'CG_FIRST_KEY' ... CG_FIRST_KEY`: a quoted
 * heredoc delimiter so the pasting shell passes every line through to the
 * child `bash` verbatim (no premature `$VAR` expansion), and that child
 * process is where `set -euo pipefail` and `exit 1` apply. Pasted into an
 * interactive bash or zsh, a failure inside the heredoc only ends the child
 * `bash`, not the terminal session, and the outer shell's own options are
 * never touched.
 */
export function buildFirstKeyScript(opts: {
  apiBase: string;
  brand: Brand;
  rawKey: string;
}): string {
  const { apiBase, brand, rawKey } = opts;
  const cfg = BRAND_CONFIG[brand];
  const api = apiBase.replace(/\/+$/, "");

  return [
    "# Run this in a private terminal, KEY stays in your shell history.",
    "# Runs in its own bash subshell, so a failure stops here without",
    "# closing this terminal or changing its settings.",
    "bash <<'CG_FIRST_KEY'",
    "set -euo pipefail",
    "",
    `KEY="${rawKey}"`,
    `API="${api}"`,
    "",
    `# 1. Deploy a starter contract (one of your 3 free contracts). --fail`,
    `#    stops the script here if the deploy itself fails.`,
    `CID=$(curl -sS --fail -X POST "$API/contracts/deploy" \\`,
    `  -H "X-Api-Key: $KEY" -H "Content-Type: application/json" \\`,
    `  -d '{"name":"${cfg.contractName}","yaml_content":"${starterYaml(cfg)}"}' \\`,
    `  | python3 -c 'import json,sys;print(json.load(sys.stdin)["contract_id"])')`,
    `if [ -z "$CID" ]; then echo "Deploy failed, no contract_id returned" >&2; exit 1; fi`,
    `echo "Deployed contract: $CID"`,
    "",
    `# 2. Validate one event against it (dry_run=true, nothing is stored).`,
    `curl -sS -X POST "$API${cfg.validatePath}/$CID?dry_run=true" \\`,
    `  -H "X-Api-Key: $KEY" -H "Content-Type: application/json" \\`,
    `  -d '{"${cfg.yamlFieldName}":"${cfg.sampleFieldValue}","${cfg.yamlEnumField}":"${cfg.enumValues[0]}"}'`,
    "CG_FIRST_KEY",
  ].join("\n");
}
