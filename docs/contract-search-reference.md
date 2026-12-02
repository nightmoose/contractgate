# Semantic contract search

DataContractGate can find related contracts, flag likely duplicates and conflicts, and suggest neighbors when you infer a new shape from samples. AISchemaGate uses the same backend: before writing another `tool_name_args` / `tool_name_result` pair, search for an existing schema with overlapping fields.

The feature is off on production until `CONTRACT_SEARCH_ENABLED` is set. Staging enables it. Self-host needs migration `055_contract_search.sql` (pgvector). Without the table, routes return HTTP 503.

Embeddings come from the vendored potion-base-8M Model2Vec model (MIT, 256 dims), no network call or paid API; a hashed-character-trigram vector is the fallback if the model fails to load. Each row records which `embedding_algo` produced it, so staging and production never compare vectors from different algorithms.

## Plans

Hosted Free and AISchemaGate Free receive HTTP 402 with `error` / `code` `plan_limit` and `resource` `contract_search` (same shape as downstream impact analysis). Paid plans (`growth`, `impact`, `aisg_pro`, `enterprise`) and self-host are allowed. The body includes upgrade copy pointing at the pricing page. Older deployments may still answer 403 with the same JSON; clients should treat either status as a plan gate when `error` or `code` is `plan_limit`.

## Endpoints

All require the org API key (or dashboard Bearer token). Scoped to the caller org.

### `GET /contracts/search/related?contract_id=&limit=`

Nearest indexed contracts by embedding similarity (`limit` 1 to 50, default 10). The source contract must already be indexed.

### `GET /contracts/search/duplicates?contract_id=`

Likely duplicates and likely conflicts among high-similarity neighbors. Field disagreement on type, required, pattern, or enum becomes a conflict.

### `POST /contracts/search/suggest`

Body: `{ "name"?, "notes"?, "samples": [ {...}, ... ] }`. Infers a YAML sketch from the samples (same engine as `POST /contracts/infer`) and returns up to five nearest indexed contracts. `close_match` is `true` when the best candidate meets the similarity floor (0.40); `false` means the neighbors returned are not close enough to treat as real matches. Clients should treat a missing `close_match` as true.

### `POST /contracts/search/reindex`

Rebuilds embeddings for every contract in the org that has a stable version. Manual repair; promote and delete also keep the index current automatically while the feature is enabled. Rate limited, see Limits below.

## SDK

Python (`contractgate.Client`):

```python
cg.search_related(contract_id="...", limit=10)
cg.search_duplicates(contract_id="...")
cg.search_suggest(samples=[{"user_id": "x"}], name="user_events")
cg.search_reindex()
```

TypeScript (`@nightmoose/contractgate-sdk`):

```ts
await client.searchRelated({ contractId, limit: 10 });
await client.searchDuplicates({ contractId });
await client.searchSuggest({ samples: [{ user_id: "x" }], name: "user_events" });
await client.searchReindex();
```

AISchemaGate SDK packages re-export the same client.

On Free plans the search methods surface the gate as HTTP 402 with `error` / `code` `plan_limit` (the TypeScript and Python clients raise their generic HTTP error type with that status). MCP tools treat 402 like 404 or 503 and report search as unavailable rather than failing the call.

## MCP

`find_similar_contracts` accepts either `contract_id` (related plus duplicates) or `samples` (suggest path). `infer_contract` may include a short `similar_contracts` list when search is available.

## Examples

**DataContractGate:** Before promoting a second `user_signup` contract, open the Related tab or call `search_duplicates` to see whether `user_registration` is a duplicate or a conflict on `email` type.

**AISchemaGate:** Call `search_suggest` with a sample tool-call payload before authoring a new MCP tool schema. Reuse the existing `list_invoices_args` contract when similarity is high and field names overlap.

## Limits

Reindex is limited to once per minute per org, on hosted and self-host alike; a call before the cooldown elapses returns HTTP 429. Suggest rejects empty `samples` and caps sample count. Related `limit` is clamped to 50.