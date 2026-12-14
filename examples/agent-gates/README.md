# Agent self-check gates

AI agents are bad at grading their own work from inside the same context that produced it. A status report can claim "304 edge cases checked" when the agent ran 37. A "done" claim can point at a commit that doesn't exist, or a test run that never happened. Prompt rules ("always report honestly") don't fix this — the model that wrote the claim is also the model checking it. Putting a mechanical gate in the line — something the claim has to pass through, not just a rule it's told to follow — gets you a repair instead of a silent miss. ([Google Cloud, "Designing better agentic loops"](https://cloud.google.com/blog/products/ai-machine-learning/designing-better-agentic-loops))

This folder is a small, working version of that idea on the DataContractGate contract engine already in this repo. Three contracts, one CLI, no new backend.

## The three contracts

All three live in [`contracts/`](contracts) and are plain DataContractGate YAML — the same ontology/quality/cross_field language used everywhere else in this repo. They parse with the published `contractgate` Python SDK and the same engine behind the public playground.

- **[`agent_status.yaml`](contracts/agent_status.yaml)** — a status report: `agent`, an ET-dated timestamp (`date_et`, pattern-enforced to a `-05:00`/`-04:00` offset), `end_state` (`DONE` / `UNFINISHED` / `CANNOT FINISH`), `summary`, `open_items` (may be empty, each item needs `text` and `owner`), optional `waiting_on`. A `freshness` quality rule on `date_et` rejects a report older than 24h — the engine checks this natively, no extra code. `agent_gate.py status` adds a second, CLI-configurable staleness check on top via `--max-age-hours` (it can only tighten that 24h window, not loosen it). Markdown status files can use a separate `End state:` line, or put the clock and the result in the heading: `## END STATE (YYYY-MM-DD, H:MM AM/PM ET): UNFINISHED (note)` followed by `- ` lines. The last status block is the one that is checked.
- **[`done_claim.yaml`](contracts/done_claim.yaml)** — a claim that something is done must carry evidence: `repo` (`owner/name`), `commit_sha` (7–40 hex chars, short or full), `branch`, optional `url`, `test_command`, `test_result` (`passed`/`failed`), `tests_passed` / `tests_total`. A `cross_field` rule rejects `tests_passed > tests_total` before anyone looks at whether the numbers are real.
- **[`agent_action.yaml`](contracts/agent_action.yaml)** — an outgoing post or message: `channel` (`x` / `email` / `slack`), `text`, `required_tags`, `from`. The contract language has no per-channel conditional rules, so the X 280-character cap, required-tag presence and sender-domain allowlist are checked by `agent_gate.py action` against [`policy.yaml`](policy.yaml) instead — documented here, not hidden.

[`examples/`](examples) has one passing and one failing JSON sample per contract, plus a sample `STATE.md`-shaped markdown file for the status command.

## Run it in one line

```bash
pip install contractgate pyyaml
curl -fsSL https://raw.githubusercontent.com/nightmoose/contractgate/main/examples/agent-gates/agent_gate.py -o agent_gate.py
python3 agent_gate.py status my_status.json
```

`agent_gate.py` depends only on the published `contractgate` SDK (PyYAML is already one of its dependencies) and the standard library. If you curl just the one file, it fetches the matching contract YAML and `policy.yaml` straight from this raw GitHub path on first use and caches nothing — a full checkout of this repo never makes that network call, since the files are already on disk next to the script.

## CLI usage

```bash
# A status report — JSON or a STATE.md-shaped markdown file (last "## " block wins)
python3 agent_gate.py status my_status.json
python3 agent_gate.py status STATE.md --max-age-hours 12

# A "this is done" claim — schema-only, or with real verification
python3 agent_gate.py done my_claim.json
python3 agent_gate.py done my_claim.json --verify   # hits the GitHub API + the evidence url

# An outgoing post/message, checked against the contract and policy.yaml
python3 agent_gate.py action my_post.json --policy policy.yaml
```

Every command prints one line per violation (`field`, `kind`, `message`) and exits `0` on pass, `1` on fail, `2` on a usage error (bad file, bad JSON, bad flags). Pass `--json` for machine-readable output. Contracts resolve from the directory next to this script by default; pass `--contract /path/to/dir` to point at your own copy.

`done --verify` checks that the commit exists on `repo` (`GET /repos/{repo}/commits/{sha}` against the GitHub REST API; set `GITHUB_TOKEN` to raise the rate limit), that it's reachable from `branch` when given, that `url` is real, and that `test_result == passed` with `tests_passed == tests_total`. A `github.com` URL is checked through that same API (the HTML page is not fetched). Any other URL must be https on port 443 and return HTTP 200. Loopback, link-local, private, and shared (CGNAT) addresses are refused, including after a redirect. `198.18.0.0/15` is the benchmark range some proxies return from DNS; it is allowed only when the request actually goes out through an HTTP proxy, and a URL that is already that address is still refused. None of that runs without `--verify` — the bare command is schema-only and instant.

Try the schema-only checks without installing anything: **[/try/agent-gates](https://app.datacontractgate.com/try/agent-gates)**.

## Wiring it into an agent loop

The gate only works if something is actually in the line, not just available to be called. Three places to put it:

```python
report = agent.write_status_report()
result = subprocess.run(
    ["python3", "agent_gate.py", "status", "-", "--json"],
    input=json.dumps(report), capture_output=True, text=True,
)
if result.returncode != 0:
    agent.repair(json.loads(result.stdout)["violations"])  # feed the violations back in, don't just retry
else:
    post(report)
```

Same pattern for a "done" claim before it's shown to a reviewer, and for an outgoing post before it's sent: run the gate, and on `FAIL` hand the violation list back to the agent as the next turn's input instead of posting/sending. That's the repair loop — the mechanical check is what makes "try again" produce a different, checkable answer instead of the same claim restated more confidently.

## Limits

- This is a shape and evidence check, not a truth check. `done --verify` confirms the commit and test result exist and match — it can't tell you the fix is *good*, only that the claim isn't fabricated.
- The 280-character cap, required tags and sender allowlist live in `agent_gate.py` and `policy.yaml`, not the contract, because the contract language doesn't have per-channel conditional rules yet.
- `date_et`'s freshness rule is fixed at 24h in the contract; `--max-age-hours` can only make the CLI's own check stricter, not loosen the contract's.

See [`docs/integrations/gate-agent-tools.md`](../../docs/integrations/gate-agent-tools.md) for the broader pattern of gating an agent's tool calls and tool results, which this is a sibling of.
