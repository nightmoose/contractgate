# DataContractGate MCP Server

**RFC-090.** Official Model Context Protocol server for Cursor, Claude Desktop,
Windsurf, VS Code Copilot, Codex, and any other MCP host.

The server is a thin stdio client of the existing gateway. It does not run
validation itself. Auth is the same API key the CLI and playbook already use.

The same server is the directory listing for both products. DataContractGate
tools infer, validate, deploy, and list quarantine (ODCS v3.1 and v3.2
contracts included). AISchemaGate uses `egress_validate`
(`POST /egress/{contract_id}`) for runtime structured-output checks and the
violation list those checks return. `CONTRACTGATE_BASE_URL` defaults to
`https://api.datacontractgate.com`.

## Install

Add this to the host's MCP config (`~/.cursor/mcp.json`, Claude Desktop
`claude_desktop_config.json`, etc.):

```json
{
  "mcpServers": {
    "contractgate": {
      "command": "npx",
      "args": ["-y", "@nightmoose/contractgate-mcp-server"],
      "env": {
        "CONTRACTGATE_API_KEY": "${CONTRACTGATE_API_KEY}"
      }
    }
  }
}
```

The package is published at
<https://www.npmjs.com/package/@nightmoose/contractgate-mcp-server>. `npx -y`
fetches the latest release on first use, so no separate install step is needed.
Official MCP Registry name: `io.github.nightmoose/contractgate`.

Restart the host after editing the config.

## Environment

| Variable | Required | Default |
|---|---|---|
| `CONTRACTGATE_API_KEY` | yes | — |
| `CONTRACTGATE_BASE_URL` | no | `https://api.datacontractgate.com` |

Never put the raw key in the config file. Reference the environment variable
the way your host supports (`${CONTRACTGATE_API_KEY}` in Cursor; Claude Desktop
reads the process environment).

Get a key at <https://app.datacontractgate.com/account>.

## Tools

### `infer_contract`

`POST /contracts/infer`. Draft YAML from real sample events. Does not persist.

| Argument | Type | Required |
|---|---|---|
| `name` | string | yes |
| `samples` | object[] | yes, ≥1 |
| `description` | string | no |

Write the returned `yaml_content` to `contracts/<name>.yaml` and review it
before deploying. Inference is a starting point. When semantic search is enabled
for your org, the response may also include `similar_contracts` (id, name,
similarity).

### `find_similar_contracts`

Related, duplicate, and conflict search, or nearest neighbors from sample records.

| Argument | Type | Required |
|---|---|---|
| `contract_id` | uuid | exactly one of `contract_id` / `samples` |
| `samples` | object[] | exactly one of `contract_id` / `samples` |
| `limit` | int | no, 1 to 50 (contract_id mode) |

With `contract_id`, returns `related` and `duplicates` payloads when search is
available. With `samples`, returns the suggest response including `nearest`.
`search_available: false` when the feature is off, plan-gated, or migration 055
is missing.

### `validate_events`

Validate events against a deployed contract or against in-flight YAML.

| Argument | Type | Required |
|---|---|---|
| `events` | object[] | yes, ≥1 |
| `contract_id` | uuid | exactly one of `contract_id` / `yaml_content` |
| `yaml_content` | string | exactly one of `contract_id` / `yaml_content` |
| `dry_run` | boolean | no, default `true` |
| `on_fail` | `quarantine` \| `drop` | no. Ingest only. Default `quarantine`. |

- `contract_id` → `POST /v1/ingest/{contract_id}`. Default `dry_run=true` (no
  audit row, no quarantine, no metered usage). Set `dry_run=false` only after a
  dry run has passed.
- `yaml_content` → `POST /playground/validate` per event. Never persists.
  `dry_run` is ignored.

`200` / `207` / `422` all return the body. Read `results[].violations` —
entries may include `received`, `expected`, and `suggestion` so you can fix
the producer or the YAML without guessing.

### `deploy_contract`

`POST /contracts/deploy`. Finds-or-creates the contract by `name`, inserts the
YAML as `stable`, deprecates prior stable versions. Refused while quarantine
is pending. `409` if that `(name, version)` already exists — bump `version:`
in the YAML and retry.

| Argument | Type | Required |
|---|---|---|
| `name` | string | yes |
| `yaml_content` | string | yes |
| `source` | string | no |
| `deployed_by` | string | no (defaults to `mcp`) |

Save the returned `contract_id`. It is not a secret.

### `get_quarantine`

`GET /quarantine`. Source quarantine rows for the caller's org, newest first.

| Argument | Type | Required |
|---|---|---|
| `contract_id` | uuid | no |
| `limit` | int | no, default 100, max 500 |
| `offset` | int | no |

### `list_contracts`

`GET /contracts`. Identities the key can see.

### `egress_validate`

`POST /egress/{contract_id}`. Validates an outbound payload against a deployed contract.

| Argument | Type | Required |
|---|---|---|
| `contract_id` | uuid | yes |
| `events` | object[] | yes, ≥1 |
| `disposition` | `block` \| `fail` \| `tag` | no, default `block` |
| `dry_run` | boolean | no, default `true` |
| `on_fail` | `quarantine` \| `drop` | no, default `quarantine` |
| `version` | string | no, default latest stable |

- Default `dry_run=true` — no audit row, no quarantine, no metered usage. Set `dry_run=false` only after a dry run has passed. `on_fail=drop` counts a live failure and stores neither row. Quarantine stays the default.

### `get_drop_counts`

`GET /contracts/{id}/drop-counts`. Minute buckets of dropped failures by reason, kept 30 days. Counts and failure metadata only.

| Argument | Type | Required |
|---|---|---|
| `contract_id` | uuid | yes |
| `hours` | int | no, default 24, max 720 |
- `200` / `207` / `422` all return the body. Read `outcomes[].violations` to repair failing records.
- **Forward `response.payload` only.** Never forward the original request body after a `block` or `fail`.
- `block` (default) drops failing records from `payload`; passing records still ship. `fail` rejects the entire batch atomically. `tag` passes all records through with per-record violation flags.

## Prompt

`integrate-contractgate` — loads the agent playbook URL
(<https://app.datacontractgate.com/llm-integration.md>) as the instruction to
follow. Use it when wiring DataContractGate into a repo for the first time.

## What this server will not do

- Live ingest by default (`validate_events` defaults to dry-run).
- Kafka / Kinesis / billing / collaborator management.
- Invent contract fields that were not in the samples.
- Sit in front of your other MCP servers. This server is a set of tools an
  agent may *choose* to call, including `egress_validate`; a model that
  skips the call skips the check. For the other MCP entry point, where the
  proxy itself is the only server the host can reach,
  see [`examples/aisg-mcp-proxy`](integrations/mcp-proxy.md).

Full executable flow without MCP: <https://app.datacontractgate.com/llm-integration.md>.
