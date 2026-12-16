# MotherDuck Flight: contract-gated load

A showcase of DataContractGate running inside a [MotherDuck
Flight](https://motherduck.com/docs/key-tasks/motherduck-flights/): a single
Python job that loads sample Stripe-style charge events into MotherDuck, with
every event validated against a data contract before it lands. Good rows are
written to a `charges` table; bad rows are quarantined with the field, rule,
and message that failed. A companion
[Dive](https://motherduck.com/docs/dive-into-data/motherduck-dives/) shows the
result and can trigger the Flight directly.

## What it shows

- **Contract-gated ingestion.** Every charge event is validated with the same
  engine the DataContractGate gateway runs — `contractgate`'s offline
  validator by default, no API key required — before anything is written.
- **Quarantine with reasons.** A failing row is never silently dropped or
  silently loaded; it lands in `charges_quarantine` with the violated field,
  violation kind, and a human-readable message.
- **Replay.** A deterministic `producer_fix()` repairs the kind of bugs a
  real producer would ship a fix for (uppercase currency, a stringified
  amount, an old enum spelling, a typo'd id prefix). Rows that can't be fixed
  without inventing data (a negative amount, a missing required field, a
  wrong id prefix) stay quarantined after replay — that's intentional, not a
  bug in the demo.
- **Idempotency.** Running the load twice, or replaying twice, does not
  duplicate rows: an event already loaded or already quarantined is skipped.

## Files

| File | What it is |
|---|---|
| `flight.py` | The Flight. Single-file Python job; entry point `main()`. Embeds the `stripe-charges` contract and a 24-event sample batch. |
| `requirements.txt` | Pinned dependencies for the Flight's runtime (`duckdb`, `contractgate`). |
| `dive.jsx` | The Dive: KPI tiles, a violations-by-rule chart, a quarantine table with reasons, recent gate runs, and two buttons that run the Flight. |
| `deploy.py` | Operator script: create/update the Flight and Dive over the MotherDuck MCP server, trigger runs, and verify row counts. Not run by this repository's CI or by an agent — a person runs it by hand. |
| `tests/test_flight.py` | Offline tests against a temporary local DuckDB file (no MotherDuck, no network). |

## Architecture

```
SAMPLE_CHARGES (24 events)
        │
        ▼
 DataContractGate validate()   (contractgate SDK, or the hosted gateway)
        │
   ┌────┴────┐
   │         │
  pass      fail
   │         │
   ▼         ▼
charges   charges_quarantine (status: open)
                  │
          producer_fix() + re-validate     (DCG_MODE=replay)
                  │
            ┌─────┴─────┐
            │           │
          pass        still fails
            │           │
            ▼           ▼
   charges (source=replay)   charges_quarantine (status: still_failing)
```

Tables live in `<DCG_DATABASE>.dcg_showcase` (default database `my_db`):

- `charges` — loaded rows: typed Stripe charge columns, the raw event as
  `raw_json`, `run_id`, `loaded_at`, and `source` (`load` or `replay`).
- `charges_quarantine` — one row per failed event: `event` (full JSON),
  `violations` (full JSON array), `first_violation_field`/`kind`/`message`
  for easy display, and `status` (`open`, `replayed`, or `still_failing`).
- `gate_runs` — one row per Flight run: `mode`, `checked`, `passed`,
  `quarantined`, `replayed`.

## Running it

### Offline (no MotherDuck account needed)

```bash
cd examples/motherduck-flight
pip install -r requirements.txt pytest
python flight.py --self-check
pytest tests/
```

`DCG_LOCAL_DUCKDB=/path/to/file.duckdb python flight.py` runs any mode
(`DCG_MODE=load|replay|reset`) against a local DuckDB file instead of
MotherDuck.

### On MotherDuck

`deploy.py` is an operator script — it is not run automatically by this
repository or by an AI agent. A person with a `MOTHERDUCK_TOKEN` runs it:

```bash
export MOTHERDUCK_TOKEN=...          # never printed or logged by this script
python deploy.py deploy              # create or update the Flight (on-demand, no schedule)
python deploy.py run --mode load     # trigger a run, poll it, print the log tail
python deploy.py run --mode replay
python deploy.py verify              # row counts per table/status, violations by rule
python deploy.py dive                # publish/update the Dive, prints its URL
```

`deploy` is idempotent: it looks up the Flight by name
(`dcg-contract-gated-load`) and updates it in place if it already exists.
Same for `dive`, by title (`DataContractGate quarantine board`).

The Flight is on-demand only (no `schedule_cron`) and runs on the smallest
instance size (`F4`), so the showcase also works on a MotherDuck Lite plan.
`deploy.py` also publishes a step-by-step run chart (`metadata.chart`) that
mirrors the `@flight-run` progress lines `flight.py` emits for each mode.

## Optional: hosted gateway mode

By default, validation runs entirely offline (`contractgate`'s local
validator — the same engine the gateway runs, no network call). To validate
against a live DataContractGate gateway instead, set both:

```bash
export CONTRACTGATE_API_KEY=cg_live_...
export CONTRACTGATE_CONTRACT_ID=<uuid>
```

When both are set, `flight.py` calls `client.ingest(...)` exactly the way
[`examples/recipes/pipeline_guardrail.py`](../recipes/pipeline_guardrail.py)
does, and loads each event's `transformed_event`. This is optional and small
by design — the showcase's default path needs no API key.

## The Dive

The Dive ("DataContractGate quarantine board") shows:

- KPI tiles: checked, loaded, quarantined (open), and replayed counts.
- A chart of violations grouped by field and rule.
- A table of quarantined rows with their status and failure reason.
- The most recent gate runs.
- Two buttons, "Run contract-gated load" and "Replay with producer fix",
  that trigger the Flight via `useRunFlight` and refresh the Dive's queries
  when the run succeeds.

`deploy.py dive` substitutes the Flight's id and the configured database
into `dive.jsx`'s `__FLIGHT_ID__` and `__DATABASE__` placeholders before
publishing.
