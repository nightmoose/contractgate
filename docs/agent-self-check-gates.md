# Agent self-check gates

AI agents are bad at grading their own work from inside the same context that produced it. A status report can claim work that never ran. A done claim can point at a commit that does not exist. Prompt rules do not fix that: the model that wrote the claim is also the model checking it.

Put the gate in the line. A status report, a done claim, or an outgoing post has to pass a contract before anyone trusts it. A done claim must carry evidence — a repository, a commit, and a test result — and that evidence is checked mechanically.

The contracts, the `agent_gate.py` CLI, and the one-line install live in [`examples/agent-gates/`](../examples/agent-gates/README.md). The same schema checks run with no account at [/try/agent-gates](https://app.datacontractgate.com/try/agent-gates). That page does not call GitHub. The CLI's `done --verify` does.

## What the CLI checks

| Command | What has to pass |
|---|---|
| `status` | The report's shape, an Eastern Time timestamp, and freshness. Markdown may use an `End state:` line, or a heading `## END STATE (YYYY-MM-DD, H:MM AM/PM ET): UNFINISHED` followed by `- ` lines. The last status block is the one that is checked. |
| `done` | Evidence is present, and `tests_passed` is not greater than `tests_total`. |
| `done --verify` | The commit exists, it is on `branch` when one is given, a `github.com` URL is confirmed through the GitHub API, any other https URL returns 200, and the test result is `passed` with the counts equal. |
| `action` | The post's shape, plus the X length cap, required tags, and sender domain in `policy.yaml`. |

`done --verify` refuses loopback, link-local, private, and shared (CGNAT) addresses, including after a redirect. `198.18.0.0/15` is the benchmark range some proxies return from DNS. It is allowed only when the request goes out through an HTTP proxy. A URL that is already an address in that range is still refused. Set `GITHUB_TOKEN` to raise the GitHub API rate limit. The token is sent only to `api.github.com`.

Inputs larger than 1 MiB are refused. Pass `-` to read from stdin.

## Limits

This is a shape and evidence check, not a judgment of whether the change is good. The 24-hour freshness rule is fixed in the contract. `--max-age-hours` can only make the CLI's own check stricter.
