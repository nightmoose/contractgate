# AISchemaGate Route Check (GitHub Action)

Reruns an agent case N times against a frozen setup and fails the job if any
run skipped a required tool or broke step ordering, even when every run's
final answer still looked fine. Installs `aischemagate` from this repo's own
checkout and runs `python -m aischemagate.route_check`, which posts the
traces to `POST /route-check` on the gateway.

```yaml
- uses: actions/checkout@v5
- uses: nightmoose/contractgate/actions/route-check@main
  with:
    case: examples/aisg-route-check/case.json
    traces: examples/aisg-route-check/traces-pass.json
    api-key: ${{ secrets.AISCHEMAGATE_API_KEY }}
```

| Input | Default | Meaning |
|---|---|---|
| `case` | (required) | JSON file holding `{case, policy}` (and optionally `traces`) |
| `traces` | `""` | JSON file holding a traces array, or `{traces: [...]}`. Required unless `case` already carries `traces` |
| `api-key` | (required) | AISchemaGate API key, from a GitHub secret |
| `base-url` | `https://api.datacontractgate.com` | Gateway URL |
| `python-version` | `3.12` | Python used to run the SDK |

Exit codes, same as the Rust and Python CLIs: `0` PASS, `1` FAIL
(release-blocking, fails this step), `2` the check could not run (bad file,
network error, 4xx/5xx).

Pin `@main` to a commit SHA once you depend on this in production.

What the check does and does not cover, the request/response shape, and the
SDK/CLI equivalents: [`docs/integrations/route-check.md`](../../docs/integrations/route-check.md).
