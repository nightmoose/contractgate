# Sandbox Key Reference

A zero-signup, 48-hour trial key. Mint one with a single unauthenticated
`POST`, use it exactly like a normal `cg_live_...` key against
`/contracts/deploy`, `POST /v1/ingest/{contract_id}`, and
`POST /egress/{contract_id}`, then either let it expire or sign up for a
free, permanent key. Built for coding agents that need to try the real
gateway without a human in the loop.

---

## Endpoint

```
POST /v1/sandbox/key
```

- **Auth**: none.
- **Body**: optional. `{}` is fine; an empty body or missing `Content-Type`
  is also fine. `{"label": "..."}` is accepted and does not change the
  response shape.
- **Per-IP cap**: 3 mints per IP per rolling 24 hours. A 4th mint from the
  same address is `429`.

### Request

```bash
curl -sS -X POST https://api.datacontractgate.com/v1/sandbox/key
```

### Response — `201 Created`

```json
{
  "api_key": "cg_live_3f9a2b1c...",
  "org_id": "5e2f6b0a-....-....-....-............",
  "plan": "sandbox",
  "expires_at": "2026-12-24T18:00:00Z",
  "limits": {
    "requests_per_second": 2,
    "burst": 5,
    "events_per_day": 500,
    "max_contracts": 3
  },
  "allowed_endpoints": [
    "POST /contracts/deploy",
    "GET /contracts",
    "GET /contracts/{id}",
    "GET /contracts/{id}/versions",
    "GET /contracts/{id}/versions/{version}",
    "POST /v1/ingest/{contract_id}",
    "GET /v1/contracts/{contract_id}/version",
    "POST /egress/{contract_id}",
    "POST /public/playground/validate",
    "GET /quarantine",
    "GET /quarantine/summary",
    "GET /quarantine/replay-history",
    "GET /me"
  ],
  "claim_url": "https://app.datacontractgate.com/auth/signup",
  "note": "This sandbox key expires in 48h. Replace it any time with a free, permanent key at https://app.datacontractgate.com/auth/signup."
}
```

`api_key` is shown exactly once — store it (e.g. `CONTRACTGATE_API_KEY`), the
same way you would a permanent key. Use it with the `X-Api-Key` header on
every later call.

### Error responses

| Status | `error` code              | Meaning |
|--------|---------------------------|---------|
| `429`  | `sandbox_rate_limited`     | This IP already minted 3 keys in the last 24h. |

---

## Limits

A sandbox key is deliberately tight — it's a trial, not a tier:

| Limit                 | Value | Same mechanism as |
|-----------------------|-------|--------------------|
| Expiry                | 48h from mint (org and key both) | — |
| Rate                  | 2 requests/second, burst 5 | RFC-021 per-key rate limit override |
| Daily events          | 500/day (ingest) | A daily variant of the RFC-083 monthly plan-limit counter |
| Contracts             | 3 per org | Free plan's contract cap |
| Routes                | Deny-by-default allowlist (see `allowed_endpoints` above) | — |

Hitting a limit returns a normal error shape with a `status` field and one
of these `error` codes:

| Status | `error` code              | Meaning |
|--------|---------------------------|---------|
| `401`  | `sandbox_key_expired`     | The key or its org passed `expires_at`. Mint a new one or sign up. |
| `403`  | `sandbox_route_forbidden` | The route isn't in `allowed_endpoints`. Billing, collaborators, search, streaming ingress, org/key management, and every other paid/admin surface are off-limits. |
| `402`  | `plan_limit`              | Over the 3-contract cap (`resource: "contracts"`). |
| `429`  | `plan_limit_exceeded`     | Over the 500-events/day cap (`plan: "sandbox"`, `period` is a `YYYY-MM-DD` day). |
| `429`  | (standard rate-limit body)| Over 2 req/s / burst 5. |

## Full flow

```bash
KEY=$(curl -sS -X POST https://api.datacontractgate.com/v1/sandbox/key | python3 -c 'import json,sys;print(json.load(sys.stdin)["api_key"])')

CID=$(curl -sS -X POST https://api.datacontractgate.com/contracts/deploy \
  -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' \
  -d '{"name":"order-events","yaml_content":"version: \"1.0\"\nname: \"order-events\"\nontology:\n  entities:\n    - name: order_id\n      type: string\n      required: true\n"}' \
  | python3 -c 'import json,sys;print(json.load(sys.stdin)["contract_id"])')

curl -sS -X POST "https://api.datacontractgate.com/v1/ingest/$CID" \
  -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' \
  -d '{"order_id": "ord_123"}'

curl -sS -X POST "https://api.datacontractgate.com/egress/$CID" \
  -H "X-Api-Key: $KEY" -H 'Content-Type: application/json' \
  -d '{"order_id": "ord_456"}'
```

See [POST /v1/ingest/{contract_id}](v1-ingest-reference.md) and
[POST /egress/{contract_id}](egress-validation-reference.md) for the full
request/response shapes — a sandbox key uses the identical endpoints, just
rate-limited and route-scoped as above.

## Graduating to a permanent key

Sign up at https://app.datacontractgate.com/auth/signup (the `claim_url` in
the mint response) for a free permanent key with the normal Free-plan limits
and the full route surface. The sandbox org and its contracts are not
transferred — redeploy the contract under the new key.
