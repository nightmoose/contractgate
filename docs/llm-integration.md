# DataContractGate: Integration Playbook for Coding Agents

**Read this file top to bottom, then execute it.** It is written for an AI
coding agent (Claude, Cursor, Codex, Copilot) working inside a user's
repository. Every step is concrete; no step requires the user to read
documentation.

- **Product:** DataContractGate: semantic data-contract enforcement at ingestion.
  Rejects bad events *before* they reach a warehouse, lakehouse, or ML pipeline.
- **Repo:** <https://github.com/nightmoose/contractgate>
- **API base URL:** `https://api.datacontractgate.com`
- **Machine index:** <https://app.datacontractgate.com/llms.txt>

**What you are going to build:** a contract YAML committed to the user's repo,
deployed as a `stable` version, and their event producer calling the validation
gateway, verified with a dry run before anything writes.

**Try one event before you ask for a key.** The anonymous playground compiles
YAML and validates one event. It stores nothing: no contract row, no audit
row, no quarantine row. A key is required for the deploy and live-ingest
steps below. It is not required to validate a sample or to read the curated
catalog.

- Page: <https://app.datacontractgate.com/playground>
- `POST /public/playground/validate` with JSON `yaml_content` (the contract)
  and `event` (one object). No `Authorization` header and no `x-api-key`.
  `200` returns `passed`, `violations`, and `disposition` (`pass`,
  `quarantine`, or `drop`). `422` is invalid YAML. `413` is a body over
  64 KiB. `429` is the per-IP limit (1 request/second, burst 8) and includes
  `Retry-After`.
- Curated contracts: `GET /public-contracts` and
  `GET /public-contract-families` (one family: `GET /public-contract-families/{id}`).
  `GET /catalog` lists org publications with public visibility. The hosted
  API returns an empty array. The dashboard catalog reads `/public-contracts`.
- Forking a family into an org, `POST /public-contract-families/{id}/fork`,
  needs an API key from <https://app.datacontractgate.com/account>.

Reference: <https://github.com/nightmoose/contractgate/blob/main/docs/public-playground-reference.md>.

> **Claude plugin.** If the host supports Claude Code / Cursor plugins:
>
> ```
> /plugin marketplace add nightmoose/contractgate
> /plugin install contractgate@contractgate
> ```
>
> That installs this playbook as a skill and the MCP server. Claude Code
> prompts for your API key on install and keeps it in secure storage. Then use
> the MCP tools below instead of curl.
>
> **MCP first.** If your host has the DataContractGate MCP server connected
> (`@nightmoose/contractgate-mcp-server` in Cursor, Claude Desktop, Windsurf, Copilot,
> Codex, …), skip the `curl` recipes below and use the typed tools:
> `infer_contract`, `validate_events`, `deploy_contract`, `get_quarantine`,
> `list_contracts`. They wrap the same endpoints, with argument validation
> and no shell-escaping. Setup: <https://app.datacontractgate.com/mcp-reference.md>.
> The rest of this playbook stays authoritative for the flow, contract shape,
> and semantics; only the transport changes.

---

## §0: Preconditions

1. Deploying and live ingest need an API key. Validating a sample does not
   (see above). When the job is to deploy and the user has no key:
   sign in at <https://app.datacontractgate.com>, then
   **Account → API keys → Create key**. Keys look like `cg_live_` + 48 hex chars.
2. The key must be in the environment, never in the repo:

   ```bash
   export CONTRACTGATE_API_KEY="cg_live_..."
   ```

**Rules you must follow:**

- **Never** write the raw key into source, config, `.env` that is tracked, a
  commit message, or a chat message. Read it from `CONTRACTGATE_API_KEY`.
- If `CONTRACTGATE_API_KEY` is unset and the task deploys or calls an
  authenticated route, stop and ask the user for it. Do not invent a key,
  and do not fall back to the self-hosted path silently. `GET /public-contracts`
  and `POST /public/playground/validate` do not need the key.
- Add `.env` / `.env.local` to `.gitignore` if the user's project stores it there.

Every request below sends the key as the `X-Api-Key` header, or alternatively
as `Authorization: Bearer <key>`. Sending both headers with different keys
returns `400`. (MCP tools read the same key from the host process
environment.)

> **If your job is to validate an LLM's JSON output** rather than wire up
> data ingestion, switch to [`llm-output-validation.md`](llm-output-validation.md)
> now. Same backend, different entry point.

---

## §1: Find the event shape in the user's repo

You need 5–20 **real** sample events. Do not invent them. Search the repo for
where structured events are produced or written:

| Look for | Typical location |
|---|---|
| `JSON.stringify(` / `json.dumps(` / `serde_json::to_string` | producer / client code |
| Kafka `produce(`, `send(`, `KafkaProducer` | streaming publishers |
| `INSERT INTO` / warehouse client `insert_rows` / `copy_from` | warehouse loaders |
| Webhook or API route handlers that accept a payload | `routes/`, `api/`, `handlers/` |
| Existing fixtures: `*.json`, `*.ndjson`, `fixtures/`, `testdata/` | tests |

Prefer real fixtures or logged payloads over hand-written examples: inference
quality is bounded by sample quality. Record, for later steps:

- the **event name** (snake_case, e.g. `user_events`, `property_listings`);
- the **file and line** where the event is sent;
- whether events go out **one at a time** or **in batches**.

---

## §2: Infer a draft contract from the samples

```bash
curl -sS -X POST "https://api.datacontractgate.com/contracts/infer" \
  -H "X-Api-Key: $CONTRACTGATE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "name": "user_events",
    "description": "Contract for user interaction events",
    "samples": [
      { "user_id": "u_123", "event_type": "purchase", "timestamp": 1714000000, "amount": 49.99 },
      { "user_id": "u_456", "event_type": "login",    "timestamp": 1714000001 }
    ]
  }'
```

Request body: `{ name, description?, samples: [ ... ] }`; every sample must be a
JSON **object**. Response:

```json
{ "yaml_content": "version: \"1.0\"\nname: user_events\n...", "field_count": 4, "sample_count": 2 }
```

Body cap on inference routes is **10 MB**. Other source formats, same auth and
response shape:

| Route | Input |
|---|---|
| `POST /contracts/infer` | JSON sample events |
| `POST /contracts/infer/csv` | CSV (header row + rows) |
| `POST /contracts/infer/url` | a public data URL to fetch and profile |
| `POST /contracts/infer/avro` | Avro schema |
| `POST /contracts/infer/proto` | Protobuf schema |
| `POST /contracts/infer/openapi` | OpenAPI spec |
| `POST /contracts/infer/json-schema` | standalone JSON Schema (request body `{name?, version?, json_schema}`; also accepts an OpenAI `response_format`/Responses `text.format` or an Anthropic tool `input_schema` and unwraps it). Rejects unsupported keywords with `400` and the JSON Pointer(s) to fix, instead of silently dropping them. |

CLI alternative: runs entirely locally, no key needed, pipes into stdout or a
file:

```bash
curl -sS "https://api.example.com/events?limit=50" \
  | contractgate infer --from-stdin --name user_events --out contracts/user_events.yaml
```

Inference is a **starting point, not the answer.** Continue to §3.

---

## §3: Write the contract file

Write `contracts/<name>.yaml` in the user's repo. Use exactly this structure:
this format is locked; do not introduce keys that are not listed in the field
reference below.

```yaml
version: "1.0"
name: "user_events"
description: "Contract for user interaction events"

ontology:
  entities:
    - name: user_id
      type: string
      required: true
      pattern: "^[a-zA-Z0-9_-]+$"
    - name: event_type
      type: string
      required: true
      enum: ["click", "view", "purchase", "login"]
    - name: timestamp
      type: integer
      required: true
    - name: amount
      type: number
      required: false
      min: 0

glossary:
  - field: amount
    description: "Monetary amount in USD"
    constraints: "must be non-negative"

metrics:
  - name: total_revenue
    formula: "sum(amount) where event_type = 'purchase'"
```

### Field reference (`ontology.entities[]`)

| Key | Applies to | Notes |
|---|---|---|
| `name` | all | Field name exactly as it appears in the JSON event. |
| `type` | all | One of `string`, `integer`, `number` (alias for `float`), `boolean`, `object`, `array`, `date`, `any`. `date` = `YYYY-MM-DD` string, real calendar date. Use `any` sparingly: it weakens the contract. |
| `required` | all | **Defaults to `true` when omitted.** Write it explicitly on every field so intent is visible in review. |
| `pattern` | `string` | Regex the value must match. |
| `enum` | `string`, `integer` | Allowed value set. |
| `min` / `max` | `integer`, `number` | Inclusive numeric bounds. |
| `min_length` / `max_length` | `string` | Length bounds. |
| `properties` | `object` | Nested list of field definitions, same shape. |
| `items` | `array` | Element constraints: a single field definition. |
| `transform` | `string` only | PII transform applied *after* validation (`kind: mask`/`hash`, optional `style`). A transform on a non-string field is a load-time error. |

`glossary[]` takes `field`, `description`, and optional `constraints`:
documentation only, not enforced. `metrics[]` and `quality[]` are optional;
leave them out rather than guessing.

### Tighten the inference before committing

Do this pass explicitly: it is where the contract stops being a schema and
starts being a contract:

1. **Enums:** if a field has a small closed set of values in the samples and the
   repo confirms it (an enum type, a constant list, a DB check constraint),
   declare `enum`. If the samples merely happen to show 3 values, do not.
2. **Patterns:** add `pattern` for IDs and codes with an obvious shape.
3. **Required:** a field absent from any single sample must be
   `required: false`.
4. **Bounds:** add `min: 0` to amounts, counts, and durations.
5. **Types:** prefer `integer` over `number` for epoch timestamps and counts.

Optional top-level keys you may set when the user asks for them, not by default:
`compliance_mode: true` (reject events containing undeclared fields).

---

## §4: Deploy the contract as a stable version

Preferred: use the `contractgate` CLI. It reads the YAML file directly, so
there is nothing to escape and no `jq` dependency. Install once:

```bash
cargo install --git https://github.com/nightmoose/contractgate contractgate
```

Then deploy:

```bash
contractgate deploy-contract contracts/user_events.yaml \
  --source app-backend --deployed-by "$USER" --json
```

Response (identical to the HTTP endpoint):

```json
{
  "contract_id": "…uuid…",
  "version_id": "…uuid…",
  "name": "user_events",
  "version": "1.0",
  "source": "app-backend",
  "deployed_by": "claude-code",
  "deployed_at": "2026-08-06T12:00:00Z",
  "deprecated_count": 0
}
```

What this does: finds or creates the contract identity by `name`, inserts the
version from the YAML as **`stable`**, and deprecates any previously stable
version (`deprecated_count`).

- **`409 Conflict`**: that `(name, version)` already exists. Bump `version:` in
  the YAML (e.g. `"1.1"`) and re-deploy. Never edit a deployed version in place.
- Deploy is refused while the contract has pending quarantined events.

**Save `contract_id`.** It is the only value from this step you need next.
Put it in the user's config or environment (e.g. `CONTRACTGATE_CONTRACT_ID`);
it is not a secret.

HTTP fallback if the CLI is not available (Windows without a Rust toolchain,
sandboxed CI, etc.):

```
POST /contracts/deploy
X-Api-Key: cg_live_…
Content-Type: application/json
```

Body: `{ name, yaml_content, source?, deployed_by? }`. `yaml_content` is the
file contents as a JSON string; a language runtime is the reliable way to
escape it. Any shell with `jq` works too:

Have a JSON Schema instead of a contract file? Send `json_schema` (a
standalone JSON Schema object) instead of `yaml_content`; the two are
mutually exclusive. `version` is optional and defaults to `"1.0"`. Preview
the conversion first with `POST /contracts/infer/json-schema` (same body
shape, nothing is saved). See
[`integrations/openai-anthropic-structured-output.md`](integrations/openai-anthropic-structured-output.md).

```bash
jq -n \
  --arg name "user_events" \
  --rawfile yaml "contracts/user_events.yaml" \
  '{name: $name, yaml_content: $yaml, source: "app-backend", deployed_by: "claude-code"}' \
| curl -sS -X POST "https://api.datacontractgate.com/contracts/deploy" \
    -H "X-Api-Key: $CONTRACTGATE_API_KEY" \
    -H "Content-Type: application/json" \
    --data-binary @-
```

---

## §5: Wire the producer to the gateway

```
POST /v1/ingest/{contract_id}
X-Api-Key: cg_live_…
Content-Type: application/json          # or application/x-ndjson
Idempotency-Key: <opaque string>        # optional, 24-hour at-most-once window
```

Body: a JSON **array** of event objects, a **single** object (treated as a
1-event batch), or NDJSON (one object per line). Query parameters:

| Param | Default | Meaning |
|---|---|---|
| `version` | latest `stable` | Pin a specific contract version. |
| `dry_run` | `false` | Validate only: no audit row, no quarantine, no forward, no metered usage. |
| `atomic` | `false` | All-or-nothing: if any event fails, nothing is persisted. |

Response body (`V1IngestResponse`):

```json
{
  "total": 2, "passed": 1, "failed": 1,
  "dry_run": false, "atomic": false,
  "resolved_version": "1.0",
  "version_pin_source": "default_stable",
  "results": [
    { "index": 0, "passed": true,  "violations": [], "validation_us": 31,
      "forwarded": true, "contract_version": "1.0", "quarantine_id": null,
      "transformed_event": { "…": "…" } },
    { "index": 1, "passed": false,
      "violations": [ { "field": "amount", "kind": "…", "message": "…" } ],
      "validation_us": 27, "forwarded": false, "contract_version": "1.0",
      "quarantine_id": "…uuid…", "transformed_event": { "…": "…" } }
  ]
}
```

**HTTP status encodes the batch outcome:** `200` all passed · `207 Multi-Status`
partial · `422 Unprocessable Entity` all failed. Treat `207` and `422` as
"contract violations", not as transport errors; read `results[].violations`.

### TypeScript

```ts
const CG_URL = "https://api.datacontractgate.com";

export async function validateAndSend(events: unknown[]) {
  const res = await fetch(
    `${CG_URL}/v1/ingest/${process.env.CONTRACTGATE_CONTRACT_ID}`,
    {
      method: "POST",
      headers: {
        "X-Api-Key": process.env.CONTRACTGATE_API_KEY!,
        "Content-Type": "application/json",
      },
      body: JSON.stringify(events),
    },
  );

  // 200 = all passed, 207 = partial, 422 = all failed.
  const body = await res.json();
  if (body.failed > 0) {
    for (const r of body.results.filter((r: any) => !r.passed)) {
      console.error("contract violation", r.index, r.violations);
    }
  }
  return body;
}
```

### Python (first-party SDK)

```bash
pip install contractgate
```

```python
import os
from contractgate import Client

cg = Client(
    base_url="https://api.datacontractgate.com",
    api_key=os.environ["CONTRACTGATE_API_KEY"],
)

result = cg.ingest(contract_id=os.environ["CONTRACTGATE_CONTRACT_ID"], events=events)
for r in result.results:
    if not r.passed:
        for v in r.violations:
            print(v.field, v.kind, v.message)
```

The SDK also ships a pure-Python local validator (`Contract.from_yaml(...)`) for
unit tests and pre-commit hooks, no network required. Use it to gate CI.

GitHub Action (copy into the user's `.github/workflows/contractgate.yml`):

```yaml
- uses: actions/checkout@v5
- uses: nightmoose/contractgate/actions/validate@main
  with:
    path: contracts
```

pre-commit (add to the user's `.pre-commit-config.yaml`):

```yaml
repos:
  - repo: https://github.com/nightmoose/contractgate
    rev: main
    hooks:
      - id: contractgate-validate
```

### Where to put the call

Insert validation at the boundary where events **leave** the user's system:
immediately before the Kafka produce, warehouse insert, or outbound POST you
found in §1. Do not scatter it across call sites; wrap the existing send in one
function like the above and call that.

### Zapier

If the events are not produced in this repo (a CRM, a form, a sheet, anything a Zap pulls), do not write a client. The producer is the DataContractGate action **Validate Record**, which posts one object to `POST /v1/ingest/{contract_id}`. A failure is quarantined and the Zap stops. The next step writes `payload` only. Setup, including the commands that put the action in the Zap editor: [`docs/zapier.md`](zapier.md).

---

## §6: Verify with a dry run (do this before removing `dry_run`)

Send one event you know is **good** and one you know is **bad** (wrong enum
value, missing required field, negative amount):

```bash
curl -sS -X POST \
  "https://api.datacontractgate.com/v1/ingest/$CONTRACTGATE_CONTRACT_ID?dry_run=true" \
  -H "X-Api-Key: $CONTRACTGATE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '[
    { "user_id": "u_1", "event_type": "purchase", "timestamp": 1714000000, "amount": 10 },
    { "user_id": "u_2", "event_type": "not_a_real_type", "timestamp": 1714000001 }
  ]'
```

Expect `207`, `passed: 1`, `failed: 1`, and a violation on `event_type` for
index 1. If **both** pass, your contract is too loose: go back to §3 and
tighten enums, patterns, and `required`. If **both** fail, read the violations:
usually a type mismatch (epoch seconds typed as `string`) or a `required` field
the samples didn't have.

Only when the dry run behaves correctly, remove `dry_run=true`.

---

## §7: Confirm in the dashboard

At <https://app.datacontractgate.com> → **Contracts → your contract**:

- **Audit**: every validated event with its decision and contract version.
- **Quarantine**: rejected events, replayable after you fix the contract or the
  producer.
- **Usage**: metered event counts against the plan.

---

## §8: Errors you will actually hit

| Status | Meaning | Fix |
|---|---|---|
| `401` | Missing or invalid `X-Api-Key` (or `Authorization: Bearer <key>`). | Check `CONTRACTGATE_API_KEY` is exported and not truncated. |
| `403` | Key is not authorized for this contract (keys can be scoped to a contract set). | Use a key scoped to this contract, or widen the key's scope in the dashboard. |
| `404` | Unknown `contract_id`, or it belongs to another org. | Re-read `contract_id` from the §4 response. |
| `409` | `(name, version)` already deployed. | Bump `version:` in the YAML. |
| `413` | Body too large. | 1 MB on most endpoints; 10 MB on `/contracts/infer/*` and `/v1/ingest/*`. Split the batch. |
| `422` | Every event in the batch failed validation. | Read `results[].violations`; this is a data or contract problem, not a transport problem. |
| `429` | Rate limited. | Back off and retry; batch events instead of sending one per request. |

---

## §9: Do not

- **Do not invent contract fields** that are not in the samples or confirmed by
  the repo. A wrong contract rejects good data.
- **Do not "fix" failing validation by removing the gate**, widening a field to
  `any`, or deleting the offending constraint. Report the violations to the user
  and ask which side is wrong: the contract or the producer.
- **Do not commit API keys**, or interpolate one into a code sample, README, or
  chat message.
- **Do not use `POST /playground/validate` or `POST /public/playground/validate`**
  for production wiring. The first is the signed-in scratchpad. The second is
  the anonymous try-it route (no key, nothing stored). Production traffic is
  `POST /v1/ingest/{contract_id}`.
- **Do not edit a deployed version in place**: deploy a new `version:`.
- **Do not skip §6.** Dry-run first is the only reason a mistake here is
  reversible.

---

## §10: Wire the outbound door (egress)

The same contract can gate what **leaves** your system. `POST /egress/{contract_id}` runs the identical `validate()` engine on any outbound payload: a reverse-ETL row, a notebook export, a state object headed to a decision model.

**Do this only when the outbound payload differs from the ingest payload.** If the outbound object is the same shape as ingest, reuse the same `contract_id`; no second contract needed.

When the outbound shape is different (a condensed state, a different object type):

1. **Collect 5–20 known-good outbound samples**: the last payloads you are willing to stand behind. Do not infer from the fouled output the trash process emitted; infer from the last clean output.

2. **Infer a second contract** from those samples, the same way as §2. Write it to `contracts/<name>_egress.yaml`.

3. **Deploy it** the same way as §4. Save the `contract_id`.

4. **Dry-run first:**

   ```bash
   curl -sS -X POST \
     "https://api.datacontractgate.com/egress/$EGRESS_CONTRACT_ID?dry_run=true" \
     -H "X-Api-Key: $CONTRACTGATE_API_KEY" \
     -H "Content-Type: application/json" \
     -d '[{ "user_id": "alice", "event_type": "purchase", "timestamp": 1714000000, "amount": 10 }]'
   ```

   Response fields to read:
   | Field | Meaning |
   |---|---|
   | `payload` | The conforming records. Forward these and nothing else. |
   | `outcomes[].action` | `included` / `blocked` / `rejected` / `tagged` |
   | `passed` / `failed` | Batch summary |
   | `violations` | Per-record rule violations |

   Default disposition is `block`: failing records are dropped from `payload`, passing records still ship.

5. **Verify:** send one known-bad object (wrong enum, negative amount) and one known-good object in the same batch. Expect `207`, `passed: 1`, `failed: 1`. If both pass, the contract is too loose: go back and tighten it.

6. **Wire the producer:** immediately before the downstream POST, call `POST /egress/{contract_id}` (live, `dry_run` omitted). **Forward `response.payload` only.** Never forward the original request body after a `block` or `fail` response.

Python (first-party SDK):

```python
result = cg.egress(
    contract_id=os.environ["EGRESS_CONTRACT_ID"],
    events=outbound_batch,
)
for r in result.outcomes:
    if r.action == "blocked":
        quarantine_locally(outbound_batch[r.index], r.violations)
forward_downstream(result.payload)
```

MCP (if host has the DataContractGate MCP server):

```
egress_validate(contract_id="<uuid>", events=[...], dry_run=true)
```

Dry-run first. Set `dry_run=false` only after the dry run behaves correctly.

**Do not:**
- Infer the egress contract from the fouled output of the process you are gating.
- Forward the original request body after a `block` or `fail`; forward `response.payload`.
- Add an `egress:` key to the contract YAML. Disposition is call-time; the YAML format is unchanged.

---

## Reference docs

| Doc | Covers |
|---|---|
[`docs/v1-ingest-reference.md`](https://github.com/nightmoose/contractgate/blob/main/docs/v1-ingest-reference.md) | Full `/v1/ingest` semantics: NDJSON, idempotency, atomic batches |
[`docs/deploy-contract-reference.md`](https://github.com/nightmoose/contractgate/blob/main/docs/deploy-contract-reference.md) | Deploy endpoint + CLI, version promotion rules |
[`docs/csv-inference-reference.md`](https://github.com/nightmoose/contractgate/blob/main/docs/csv-inference-reference.md) | CSV and URL inference |
[`docs/quarantine-replay-reference.md`](https://github.com/nightmoose/contractgate/blob/main/docs/quarantine-replay-reference.md) | Reviewing and replaying rejected events |
[`docs/pii-masking-reference.md`](https://github.com/nightmoose/contractgate/blob/main/docs/pii-masking-reference.md) | `transform:` field masking and hashing |
[`/openapi.json`](https://api.datacontractgate.com/openapi.json) | Machine-readable route inventory |

**Self-hosting instead?** `git clone https://github.com/nightmoose/contractgate
&& make demo` runs the real gateway locally at `http://localhost:3000` with no
account, no key, and no cloud dependency. The steps above still apply: swap the
base URL and drop the `X-Api-Key` header.
