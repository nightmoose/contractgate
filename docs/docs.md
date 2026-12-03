# DataContractGate and AISchemaGate docs index

Markdown index of the real documentation in this repo, for AI agents and anyone else who wants a flat list instead of the HTML docs site. Two products share one Rust gateway and one API key: DataContractGate validates data on the way in, AISchemaGate validates model output on the way out.

API base URL: https://api.datacontractgate.com
Dashboard: https://app.datacontractgate.com
Source: https://github.com/nightmoose/contractgate

Agent-specific indexes: [llms.txt](https://app.datacontractgate.com/llms.txt) (short, with the no-key playground and MCP install) and [llms-full.txt](https://app.datacontractgate.com/llms-full.txt) (the reference docs below, concatenated for one-shot ingestion).

## DataContractGate

Validates events against a YAML contract (ontology, types, patterns, enums, computed metrics) before they reach a warehouse, lakehouse, or ML pipeline.

- [Integration playbook for coding agents](https://app.datacontractgate.com/llm-integration.md): paste into Claude, Cursor, or Codex to infer a contract from real samples, deploy it, and wire a producer to ingest.
- [POST /v1/ingest/{contract_id}](https://github.com/nightmoose/contractgate/blob/main/docs/v1-ingest-reference.md): the universal HTTP ingest endpoint. JSON arrays or NDJSON, idempotency keys, atomic batches, version pinning, dry runs.
- [Quarantine and replay](https://github.com/nightmoose/contractgate/blob/main/docs/quarantine-replay-reference.md): review events that failed validation and replay them against a corrected contract version.
- [Per-run quarantine](https://github.com/nightmoose/contractgate/blob/main/docs/quarantine-batch-reference.md): tag a batch with `X-Batch-Id` and check `GET /quarantine/summary` for that run.
- [Drop mode](https://github.com/nightmoose/contractgate/blob/main/docs/drop-mode-reference.md): count a failing record and store nothing, instead of quarantining it.
- [PII masking](https://github.com/nightmoose/contractgate/blob/main/docs/pii-masking-reference.md): declarative `transform` rules that mask or hash fields after validation, before storage.
- [Anonymous playground](https://app.datacontractgate.com/playground): validate one event against contract YAML with no account and no API key. Reference: [public-playground-reference.md](https://github.com/nightmoose/contractgate/blob/main/docs/public-playground-reference.md).
- [Public catalog](https://app.datacontractgate.com/catalog): ready-to-fork contracts for common exports (Stripe, Shopify, QuickBooks, HubSpot, Salesforce, GA4, Square, Xero, and more). Full listing: [catalog.md](https://app.datacontractgate.com/catalog.md). Reference: [public-catalog-reference.md](https://github.com/nightmoose/contractgate/blob/main/docs/public-catalog-reference.md).
- [Contract families](https://github.com/nightmoose/contractgate/blob/main/docs/contract-families-reference.md): link contracts for the same data as it moves through ingest, intermediate stages, and egress.
- [MCP server](https://app.datacontractgate.com/mcp-reference.md): official stdio MCP package (`npx -y @nightmoose/contractgate-mcp-server`) with typed tools for infer, dry-run, deploy, and quarantine.
- [Contract deploy](https://github.com/nightmoose/contractgate/blob/main/docs/deploy-contract-reference.md): `POST /contracts/deploy` and the `contractgate deploy-contract` CLI promote a contract to stable in one atomic step.
- [CSV and URL inference](https://github.com/nightmoose/contractgate/blob/main/docs/csv-inference-reference.md): generate a draft contract from a CSV file or a public data URL.
- [Semantic contract search](https://github.com/nightmoose/contractgate/blob/main/docs/contract-search-reference.md): related, duplicate, conflict, and suggest endpoints; MCP `find_similar_contracts`; SDK helpers.
- [Readiness Review](https://github.com/nightmoose/contractgate/blob/main/docs/readiness-review-reference.md): `contractgate review` infers a draft contract from a CSV and writes a report of rejected rows with PII masked.
- [Batch: Snowflake and Databricks](https://github.com/nightmoose/contractgate/blob/main/docs/batch-snowflake-databricks-reference.md): generate dbt tests and a `check-table` violation query from a contract.
- [DataContractGate and dbt contracts](https://github.com/nightmoose/contractgate/blob/main/docs/datacontractgate-and-dbt-contracts.md): two-way converter between dbt model contracts and DataContractGate contracts, plus a drift check.
- [Where to enforce contracts](https://github.com/nightmoose/contractgate/blob/main/docs/architecture/where-to-enforce-contracts.md): where ingest, mid-stream, egress, and AISchemaGate checks each fit in a pipeline.
- [Zapier](https://github.com/nightmoose/contractgate/blob/main/docs/zapier.md): Validate Record action that posts a Zap's record to ingest and stops the Zap on failure.

### Recipes

- [Webhook quarantine firewall](https://github.com/nightmoose/contractgate/blob/main/examples/recipes/webhook_quarantine_firewall.py): a receiver that forwards only the masked, passing ingest payload.
- [Dagster and Prefect guardrail](https://github.com/nightmoose/contractgate/blob/main/examples/recipes/pipeline_guardrail.py): gate batch rows before a warehouse load.
- [Quarantine replay recipe](https://github.com/nightmoose/contractgate/blob/main/examples/recipes/quarantine_replay.py): inspect `GET /quarantine` and replay with `POST /contracts/{id}/quarantine/replay`.
- [Redpanda Connect](https://github.com/nightmoose/contractgate/blob/main/docs/examples/redpanda-connect/README.md): validate every JSON message with the built-in `http` processor, routing passes to a clean topic and failures to quarantine.

## AISchemaGate

Validates structured model output and agent tool calls against the same contracts and the same engine, on the way out (`POST /egress/{contract_id}`).

- [LLM output validation playbook](https://app.datacontractgate.com/llm-output-validation.md): paste in to validate an LLM's JSON output (OpenAI, Anthropic, vLLM, Ollama, LangChain, CrewAI, MCP).
- [POST /egress/{contract_id}](https://github.com/nightmoose/contractgate/blob/main/docs/egress-validation-reference.md): the same validation engine as ingest, run against outbound payloads.
- [LLMGate SDK reference](https://app.datacontractgate.com/llm-sdk-reference.md): Python and TypeScript `LLMGate`: `completion` / `message` / `validate_only`, bounded auto-repair, `mask_prompt`.
- [Vercel AI SDK](https://github.com/nightmoose/contractgate/blob/main/docs/integrations/vercel-ai-sdk.md): `aischemagateGuardrail` (`wrapGenerate`) and `validateStructuredOutput` from `@nightmoose/aischemagate`.
- [OpenAI, Anthropic, Pydantic, Instructor](https://github.com/nightmoose/contractgate/blob/main/docs/integrations/openai-anthropic-structured-output.md): catches value drift (bad enum case, out-of-range numbers, extra keys) that JSON Schema and Pydantic let through.
- [LangChain, LlamaIndex, Instructor](https://github.com/nightmoose/contractgate/blob/main/docs/integrations/python-framework-adapters.md): Python output parsers and a before-Pydantic Instructor hook.
- [Gate an agent's tools](https://github.com/nightmoose/contractgate/blob/main/docs/integrations/gate-agent-tools.md): check tool-call arguments and tool results against a contract, from inside the tool's own code. Start here for agent tool gating.
- [LangGraph tool gate](https://github.com/nightmoose/contractgate/blob/main/docs/integrations/langgraph-tool-gate.md): `compliance_mode` checks on tool arguments via `POST /egress/{contract_id}`.
- [MCP proxy](https://github.com/nightmoose/contractgate/blob/main/docs/integrations/mcp-proxy.md): a local stdio proxy in front of other MCP tool servers that gates every `tools/call`'s arguments and result, so the model cannot skip the check.
- [Repeat-run route check](https://github.com/nightmoose/contractgate/blob/main/docs/integrations/route-check.md): `POST /route-check` reruns a case N times under a frozen setup and fails the release if any run skipped a required tool or broke step ordering.

## Reference

- [Integration guides index](https://github.com/nightmoose/contractgate/blob/main/docs/integrations/README.md): the full table of copy-paste integration guides for both products.
- [OpenAPI spec](https://api.datacontractgate.com/openapi.json): machine-readable route inventory for the whole gateway.
- [Self-hosted quickstart](https://github.com/nightmoose/contractgate#try-it-in-10-minutes-self-hosted-free): `make demo` runs the real gateway locally, no account, no API key.
