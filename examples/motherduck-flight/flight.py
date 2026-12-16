#!/usr/bin/env python3
"""MotherDuck Flight: load Stripe-style charge events through DataContractGate.

Single-file Flight (see the MotherDuck Flight guide: entry point ``main()``,
config as environment variables, ``md:`` connection, ``CREATE DATABASE IF
NOT EXISTS``). Good events land in ``dcg_showcase.charges``; bad events are
quarantined in ``dcg_showcase.charges_quarantine`` with the violated field,
violation kind and message. ``replay`` mode applies a deterministic producer
fix to quarantined rows, re-validates with DataContractGate, and loads the
rows that now pass.

Config (environment variables, all optional):

    DCG_MODE           "load" (default) | "replay" | "reset"
    DCG_DATABASE        MotherDuck database name. Default "my_db".
    DCG_LOCAL_DUCKDB    Path to a local DuckDB file. When set, this Flight
                         connects there instead of MotherDuck — no token or
                         network access needed. Used by the test suite and
                         by ``--self-check``.

Validation is the Python SDK's offline validator (``contractgate.Contract``
/ ``contractgate.CompiledContract.validate``), the same engine the hosted
gateway runs, so no API key is required. When ``CONTRACTGATE_API_KEY`` and
``CONTRACTGATE_CONTRACT_ID`` are both set, this Flight calls the hosted
gateway instead, exactly as ``examples/recipes/pipeline_guardrail.py`` does
(``client.ingest``; same ``gate_records`` shape: ``transformed_event`` is
what gets loaded).

Offline check (no MotherDuck, no API key):

    python flight.py --self-check
"""

from __future__ import annotations

import json
import os
import sys
import uuid
from datetime import datetime, timezone
from typing import Any

import duckdb

SCHEMA = "dcg_showcase"

# ---------------------------------------------------------------------------
# Embedded contract — must stay byte-for-byte identical to
# catalog/seeds/stripe-charges/contract.yaml (see tests/test_flight.py). A
# Flight is a single file and cannot read another file in this repository at
# MotherDuck runtime, so the contract is embedded rather than loaded from disk.
# ---------------------------------------------------------------------------

CONTRACT_YAML = """version: "1.0"
name: "stripe-charges"
description: "Stripe Charge object — core fields of an exported Stripe charge. Compatible with Stripe's API Charge object; not affiliated with Stripe."

ontology:
  entities:
    - name: id
      type: string
      required: true
      pattern: "^(ch|py)_[A-Za-z0-9]+$"
    - name: object
      type: string
      required: true
      enum: ["charge"]
    - name: amount
      type: integer
      required: true
      min: 0
    - name: amount_captured
      type: integer
      required: false
      min: 0
    - name: amount_refunded
      type: integer
      required: false
      min: 0
    - name: currency
      type: string
      required: true
      pattern: "^[a-z]{3}$"
    - name: customer
      type: string
      required: false
      pattern: "^cus_[A-Za-z0-9]+$"
    - name: description
      type: string
      required: false
    - name: paid
      type: boolean
      required: true
    - name: refunded
      type: boolean
      required: true
    - name: captured
      type: boolean
      required: false
    - name: status
      type: string
      required: true
      enum: ["succeeded", "pending", "failed"]
    - name: created
      type: integer
      required: true
      min: 0
    - name: livemode
      type: boolean
      required: false
    - name: receipt_email
      type: string
      required: false
      format: email
    - name: payment_intent
      type: string
      required: false
      pattern: "^pi_[A-Za-z0-9]+$"

glossary:
  - field: id
    description: "Charge id. Card charges use the ch_ prefix. Some bank-debit charges and Connect payment objects returned by the Charges API use py_. Other Stripe prefixes do not belong on this field."
    constraints: "ch_ or py_, then alphanumeric"
  - field: amount
    description: "Amount intended to be collected, in the smallest currency unit (e.g. cents)."
    constraints: "non-negative integer"
  - field: currency
    description: "Three-letter ISO currency code, lowercase."
    constraints: "ISO 4217, lowercase"
  - field: status
    description: "The status of the payment."
    constraints: "one of succeeded, pending, failed"
  - field: created
    description: "Time at which the object was created (Unix epoch seconds)."
    constraints: "non-negative integer"
"""

# ---------------------------------------------------------------------------
# Sample batch — ~24 Stripe-style charge events. 17 are clean. 7 carry a
# distinct, realistic producer bug: 4 are the kind a producer fix can repair
# deterministically (currency case, a stringified amount, a renamed enum
# value, a typo'd id prefix on a secondary field); 3 cannot be repaired
# without inventing data (a negative amount, a missing required field, and a
# charge id with the wrong prefix) and stay quarantined after replay.
# ---------------------------------------------------------------------------

SAMPLE_CHARGES: list[dict[str, Any]] = [
    {
        "id": "ch_g001", "object": "charge", "amount": 1999, "currency": "usd",
        "customer": "cus_abc001", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732000001, "receipt_email": "a1@example.com", "payment_intent": "pi_abc001",
    },
    {
        "id": "ch_g002", "object": "charge", "amount": 2500, "currency": "usd",
        "customer": "cus_abc002", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732000050,
    },
    {
        "id": "ch_g003", "object": "charge", "amount": 500, "currency": "usd",
        "paid": False, "refunded": False, "status": "pending", "created": 1732000100,
    },
    {
        "id": "ch_g004", "object": "charge", "amount": 10000, "currency": "usd",
        "customer": "cus_abc004", "paid": True, "refunded": True, "captured": True,
        "status": "succeeded", "created": 1732000150, "amount_refunded": 10000,
    },
    {
        "id": "py_g005", "object": "charge", "amount": 7500, "currency": "eur",
        "customer": "cus_abc005", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732000200, "payment_intent": "pi_abc005",
    },
    {
        "id": "ch_g006", "object": "charge", "amount": 1200, "currency": "gbp",
        "paid": True, "refunded": False, "status": "succeeded", "created": 1732000250,
        "livemode": True,
    },
    {
        "id": "ch_g007", "object": "charge", "amount": 3300, "currency": "usd",
        "customer": "cus_abc007", "paid": False, "refunded": False, "status": "failed",
        "created": 1732000300,
    },
    {
        "id": "ch_g008", "object": "charge", "amount": 450, "currency": "usd",
        "paid": True, "refunded": False, "status": "succeeded", "created": 1732000350,
        "description": "Monthly subscription",
    },
    {
        "id": "ch_g009", "object": "charge", "amount": 890000, "currency": "jpy",
        "customer": "cus_abc009", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732000400,
    },
    {
        "id": "ch_g010", "object": "charge", "amount": 1599, "currency": "usd",
        "paid": True, "refunded": False, "status": "succeeded", "created": 1732000450,
        "receipt_email": "a10@example.com",
    },
    {
        "id": "ch_g011", "object": "charge", "amount": 2200, "currency": "usd",
        "customer": "cus_abc011", "paid": False, "refunded": False, "status": "pending",
        "created": 1732000500,
    },
    {
        "id": "ch_g012", "object": "charge", "amount": 999, "currency": "cad",
        "paid": True, "refunded": False, "status": "succeeded", "created": 1732000550,
    },
    {
        "id": "ch_g013", "object": "charge", "amount": 15000, "currency": "usd",
        "customer": "cus_abc013", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732000600, "amount_captured": 15000,
    },
    {
        "id": "ch_g014", "object": "charge", "amount": 320, "currency": "usd",
        "paid": True, "refunded": False, "status": "succeeded", "created": 1732000650,
    },
    {
        "id": "py_g015", "object": "charge", "amount": 4800, "currency": "usd",
        "customer": "cus_abc015", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732000700, "payment_intent": "pi_abc015",
    },
    {
        "id": "ch_g016", "object": "charge", "amount": 60000, "currency": "usd",
        "paid": True, "refunded": False, "status": "failed", "created": 1732000750,
    },
    {
        "id": "ch_g017", "object": "charge", "amount": 1750, "currency": "usd",
        "customer": "cus_abc017", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732000800, "description": "One-time purchase",
    },
    # --- fixable producer bugs -------------------------------------------
    {
        # Uppercase currency — pattern_mismatch on currency.
        "id": "ch_b001", "object": "charge", "amount": 4200, "currency": "USD",
        "customer": "cus_bad001", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732000900,
    },
    {
        # Old status spelling — enum_violation on status.
        "id": "ch_b003", "object": "charge", "amount": 1800, "currency": "usd",
        "paid": True, "refunded": False, "status": "complete", "created": 1732001100,
    },
    {
        # Amount shipped as a string — type_mismatch on amount.
        "id": "ch_b006", "object": "charge", "amount": "3300", "currency": "usd",
        "customer": "cus_bad006", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732001400,
    },
    {
        # Typo'd customer id prefix — pattern_mismatch on customer.
        "id": "ch_b007", "object": "charge", "amount": 2600, "currency": "usd",
        "customer": "cust_1a2b3c4d5e", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732001500,
    },
    # --- unfixable producer bugs ------------------------------------------
    {
        # Negative amount — range_violation on amount. No fix invents a sign.
        "id": "ch_b002", "object": "charge", "amount": -1500, "currency": "usd",
        "customer": "cus_bad002", "paid": True, "refunded": False, "status": "succeeded",
        "created": 1732001000,
    },
    {
        # Missing required field — missing_required_field on created. No fix
        # invents a creation time.
        "id": "ch_b004", "object": "charge", "amount": 990, "currency": "usd",
        "paid": True, "refunded": False, "status": "succeeded",
    },
    {
        # Wrong id prefix — pattern_mismatch on id. No fix invents a new id.
        "id": "sub_9f8e7d1a", "object": "charge", "amount": 500, "currency": "usd",
        "paid": True, "refunded": False, "status": "succeeded", "created": 1732001300,
    },
]


# ---------------------------------------------------------------------------
# Connection
# ---------------------------------------------------------------------------


def connect(database: str) -> duckdb.DuckDBPyConnection:
    """Connect to MotherDuck, or to a local DuckDB file for offline testing.

    Either way, the database ends up attached under the alias ``database``,
    so every query in this Flight can use the same three-part
    ``"{database}"."{schema}".table`` form regardless of which path ran.

    On MotherDuck, this is a Dive action: a viewer is waiting on the run, so
    attach only ``database`` (``attach_mode=single``) instead of the whole
    workspace. That mode requires the database to already exist; on the very
    first run it doesn't yet, so fall back to a full ``md:`` connection just
    long enough to create it.
    """
    local_path = os.environ.get("DCG_LOCAL_DUCKDB")
    if local_path:
        con = duckdb.connect(":memory:")
        escaped = local_path.replace("'", "''")
        con.execute(f"ATTACH '{escaped}' AS \"{database}\"")
        return con
    try:
        return duckdb.connect(f"md:{database}?attach_mode=single")
    except duckdb.Error:
        con = duckdb.connect("md:")
        con.execute(f'CREATE DATABASE IF NOT EXISTS "{database}"')
        return con


def qname(database: str, schema: str, table: str) -> str:
    return f'"{database}"."{schema}".{table}'


def ensure_schema(con: Any, database: str, schema: str) -> None:
    con.execute(f'CREATE SCHEMA IF NOT EXISTS "{database}"."{schema}"')


def ensure_tables(con: Any, database: str, schema: str) -> None:
    ensure_schema(con, database, schema)
    con.execute(
        f"""
        CREATE TABLE IF NOT EXISTS {qname(database, schema, "charges")} (
            id VARCHAR,
            object VARCHAR,
            amount BIGINT,
            amount_captured BIGINT,
            amount_refunded BIGINT,
            currency VARCHAR,
            customer VARCHAR,
            description VARCHAR,
            paid BOOLEAN,
            refunded BOOLEAN,
            captured BOOLEAN,
            status VARCHAR,
            created BIGINT,
            livemode BOOLEAN,
            receipt_email VARCHAR,
            payment_intent VARCHAR,
            raw_json JSON,
            run_id VARCHAR,
            loaded_at TIMESTAMP,
            source VARCHAR
        )
        """
    )
    con.execute(
        f"""
        CREATE TABLE IF NOT EXISTS {qname(database, schema, "charges_quarantine")} (
            quarantine_id VARCHAR,
            run_id VARCHAR,
            event_id VARCHAR,
            event JSON,
            violations JSON,
            first_violation_field VARCHAR,
            first_violation_kind VARCHAR,
            first_violation_message VARCHAR,
            status VARCHAR,
            quarantined_at TIMESTAMP,
            replayed_at TIMESTAMP
        )
        """
    )
    con.execute(
        f"""
        CREATE TABLE IF NOT EXISTS {qname(database, schema, "gate_runs")} (
            run_id VARCHAR,
            mode VARCHAR,
            started_at TIMESTAMP,
            checked INTEGER,
            passed INTEGER,
            quarantined INTEGER,
            replayed INTEGER
        )
        """
    )


# ---------------------------------------------------------------------------
# Validation — local SDK validator by default, hosted gateway when configured
# ---------------------------------------------------------------------------


def _compiled_contract():
    from contractgate import Contract

    return Contract.from_yaml(CONTRACT_YAML).compile()


def _hosted_client():
    api_key = os.environ.get("CONTRACTGATE_API_KEY")
    contract_id = os.environ.get("CONTRACTGATE_CONTRACT_ID")
    if api_key and contract_id:
        from contractgate import Client

        return Client(api_key=api_key), contract_id
    return None, None


def _violation_dicts(violations: Any) -> list[dict[str, str]]:
    return [
        {"field": v.field, "kind": getattr(v.kind, "value", v.kind), "message": v.message}
        for v in violations
    ]


def validate_events(events: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Validate ``events`` and return ``[{event, passed, violations}, ...]``.

    ``event`` is the row to load when ``passed`` is true. Uses the hosted
    gateway when ``CONTRACTGATE_API_KEY`` and ``CONTRACTGATE_CONTRACT_ID``
    are both set (same call shape as
    ``examples/recipes/pipeline_guardrail.py``'s ``ingest_and_gate``); the
    local offline validator otherwise.
    """
    if not events:
        return []
    client, contract_id = _hosted_client()
    if client is not None:
        response = client.ingest(contract_id=contract_id, events=events)
        results = []
        for row in response.results:
            results.append(
                {
                    "event": row.transformed_event,
                    "passed": row.passed,
                    "violations": _violation_dicts(row.violations),
                }
            )
        return results
    compiled = _compiled_contract()
    results = []
    for event in events:
        result = compiled.validate(event)
        results.append(
            {
                "event": event,
                "passed": result.passed,
                "violations": _violation_dicts(result.violations),
            }
        )
    return results


# ---------------------------------------------------------------------------
# Producer fix — deterministic repairs a producer would ship
# ---------------------------------------------------------------------------


def producer_fix(event: dict[str, Any]) -> dict[str, Any]:
    """Apply the fixes a producer would ship for the bugs this demo seeds.

    Lowercases currency, casts a numeric-string amount to an integer, maps
    the old ``"complete"`` status to ``"succeeded"``, and normalizes a
    typo'd ``cust_`` customer-id prefix to ``cus_``. Does not touch a
    negative amount, invent a missing field, or guess a correct id prefix —
    those stay quarantined.
    """
    fixed = dict(event)
    currency = fixed.get("currency")
    if isinstance(currency, str):
        fixed["currency"] = currency.lower()
    amount = fixed.get("amount")
    if isinstance(amount, str) and amount.strip().lstrip("-").isdigit():
        fixed["amount"] = int(amount.strip())
    if fixed.get("status") == "complete":
        fixed["status"] = "succeeded"
    customer = fixed.get("customer")
    if isinstance(customer, str) and customer.startswith("cust_"):
        fixed["customer"] = "cus_" + customer[len("cust_") :]
    return fixed


# ---------------------------------------------------------------------------
# Row shaping + inserts
# ---------------------------------------------------------------------------

_CHARGE_FIELDS = (
    "id", "object", "amount", "amount_captured", "amount_refunded", "currency",
    "customer", "description", "paid", "refunded", "captured", "status",
    "created", "livemode", "receipt_email", "payment_intent",
)


def _charge_row(event: dict[str, Any], run_id: str, source: str) -> tuple:
    return (
        *[event.get(name) for name in _CHARGE_FIELDS],
        json.dumps(event),
        run_id,
        datetime.now(timezone.utc),
        source,
    )


def _quarantine_row(event: dict[str, Any], violations: list[dict[str, str]], run_id: str) -> tuple:
    first = violations[0] if violations else {"field": "", "kind": "", "message": ""}
    return (
        str(uuid.uuid4()),
        run_id,
        event.get("id"),
        json.dumps(event),
        json.dumps(violations),
        first["field"],
        first["kind"],
        first["message"],
        "open",
        datetime.now(timezone.utc),
        None,
    )


def _insert_charges(con: Any, database: str, schema: str, rows: list[tuple]) -> None:
    if not rows:
        return
    placeholders = ", ".join(["?"] * len(rows[0]))
    con.executemany(
        f"INSERT INTO {qname(database, schema, 'charges')} VALUES ({placeholders})", rows
    )


def _insert_quarantine(con: Any, database: str, schema: str, rows: list[tuple]) -> None:
    if not rows:
        return
    placeholders = ", ".join(["?"] * len(rows[0]))
    con.executemany(
        f"INSERT INTO {qname(database, schema, 'charges_quarantine')} VALUES ({placeholders})",
        rows,
    )


def _insert_gate_run(
    con: Any,
    database: str,
    schema: str,
    run_id: str,
    mode: str,
    checked: int,
    passed: int,
    quarantined: int,
    replayed: int,
) -> None:
    con.execute(
        f"INSERT INTO {qname(database, schema, 'gate_runs')} VALUES (?, ?, ?, ?, ?, ?, ?)",
        [run_id, mode, datetime.now(timezone.utc), checked, passed, quarantined, replayed],
    )


# ---------------------------------------------------------------------------
# Run progress — see the "Making a run visualizable" MotherDuck guide. The
# matching Mermaid chart (node ids: mode, validate_load, load_pass,
# quarantine_fail, fix, validate_replay, load_replay, mark_failing, drop)
# lives in deploy.py's ``FLIGHT_CHART``, sent as ``metadata.chart`` — not
# here, since a chart declaration does not belong in Flight source.
# ---------------------------------------------------------------------------


def _progress(node: str, status: str, **fields: Any) -> None:
    parts = [f"@flight-run {node} {status}"]
    for key, value in fields.items():
        text = str(value)
        if " " in text or "=" in text:
            text = f'"{text}"'
        parts.append(f"{key}={text}")
    print(" ".join(parts), flush=True)


# ---------------------------------------------------------------------------
# Modes
# ---------------------------------------------------------------------------


def run_load(
    con: Any, database: str, schema: str, events: list[dict[str, Any]]
) -> dict[str, Any]:
    """Validate ``events`` and load passes; quarantine failures.

    Idempotent: an event whose id is already loaded, or already sitting in
    quarantine (any status), is skipped rather than reprocessed.
    """
    ensure_tables(con, database, schema)
    run_id = str(uuid.uuid4())

    loaded_ids = {
        row[0] for row in con.execute(f"SELECT id FROM {qname(database, schema, 'charges')}").fetchall()
    }
    quarantined_ids = {
        row[0]
        for row in con.execute(
            f"SELECT event_id FROM {qname(database, schema, 'charges_quarantine')}"
        ).fetchall()
    }
    seen = loaded_ids | quarantined_ids

    to_check = [event for event in events if event.get("id") not in seen]
    skipped = len(events) - len(to_check)

    _progress("mode", "ok", branch="load")
    _progress("validate_load", "running")
    results = validate_events(to_check)
    charge_rows = []
    quarantine_rows = []
    for result in results:
        if result["passed"]:
            charge_rows.append(_charge_row(result["event"], run_id, source="load"))
        else:
            quarantine_rows.append(_quarantine_row(result["event"], result["violations"], run_id))
    _progress("validate_load", "ok", rows=len(to_check))

    _progress("load_pass", "running")
    _insert_charges(con, database, schema, charge_rows)
    _progress("load_pass", "ok", rows=len(charge_rows), effect=f"table:{database}.{schema}.charges")
    _progress("quarantine_fail", "running")
    _insert_quarantine(con, database, schema, quarantine_rows)
    _progress(
        "quarantine_fail", "ok", rows=len(quarantine_rows),
        effect=f"table:{database}.{schema}.charges_quarantine",
    )
    _insert_gate_run(
        con, database, schema, run_id, "load",
        checked=len(to_check), passed=len(charge_rows), quarantined=len(quarantine_rows), replayed=0,
    )
    return {
        "run_id": run_id,
        "mode": "load",
        "checked": len(to_check),
        "loaded": len(charge_rows),
        "quarantined": len(quarantine_rows),
        "skipped": skipped,
    }


def run_replay(con: Any, database: str, schema: str) -> dict[str, Any]:
    """Apply ``producer_fix`` to open quarantine rows, re-validate, and load passes."""
    ensure_tables(con, database, schema)
    run_id = str(uuid.uuid4())

    open_rows = con.execute(
        f"SELECT quarantine_id, event FROM {qname(database, schema, 'charges_quarantine')} "
        "WHERE status = 'open'"
    ).fetchall()
    quarantine_ids = [row[0] for row in open_rows]
    original_events = [json.loads(row[1]) for row in open_rows]

    _progress("mode", "ok", branch="replay")
    _progress("fix", "running")
    fixed_events = [producer_fix(event) for event in original_events]
    _progress("fix", "ok", rows=len(fixed_events))

    _progress("validate_replay", "running")
    results = validate_events(fixed_events)
    _progress("validate_replay", "ok", rows=len(results))

    charge_rows = []
    replayed_ids: list[str] = []
    still_failing_params: list[list[Any]] = []
    now = datetime.now(timezone.utc)
    for quarantine_id, result in zip(quarantine_ids, results):
        if result["passed"]:
            charge_rows.append(_charge_row(result["event"], run_id, source="replay"))
            replayed_ids.append(quarantine_id)
        else:
            first = result["violations"][0] if result["violations"] else {
                "field": "", "kind": "", "message": "",
            }
            still_failing_params.append(
                [now, json.dumps(result["violations"]), first["field"], first["kind"], first["message"], quarantine_id]
            )

    _progress("load_replay", "running")
    _insert_charges(con, database, schema, charge_rows)
    if replayed_ids:
        placeholders = ", ".join(["?"] * len(replayed_ids))
        con.execute(
            f"""
            UPDATE {qname(database, schema, 'charges_quarantine')}
            SET status = 'replayed', replayed_at = ?
            WHERE quarantine_id IN ({placeholders})
            """,
            [now, *replayed_ids],
        )
    _progress(
        "load_replay", "ok", rows=len(charge_rows), effect=f"table:{database}.{schema}.charges",
    )

    _progress("mark_failing", "running")
    for params in still_failing_params:
        con.execute(
            f"""
            UPDATE {qname(database, schema, 'charges_quarantine')}
            SET status = 'still_failing', replayed_at = ?, violations = ?,
                first_violation_field = ?, first_violation_kind = ?, first_violation_message = ?
            WHERE quarantine_id = ?
            """,
            params,
        )
    _progress(
        "mark_failing", "ok", rows=len(still_failing_params),
        effect=f"table:{database}.{schema}.charges_quarantine",
    )

    still_failing = len(quarantine_ids) - len(replayed_ids)
    _insert_gate_run(
        con, database, schema, run_id, "replay",
        checked=len(quarantine_ids), passed=len(replayed_ids), quarantined=0, replayed=len(replayed_ids),
    )
    return {
        "run_id": run_id,
        "mode": "replay",
        "checked": len(quarantine_ids),
        "replayed": len(replayed_ids),
        "still_failing": still_failing,
    }


def run_reset(con: Any, database: str, schema: str) -> dict[str, Any]:
    """Drop the showcase tables so the next ``load`` starts clean."""
    ensure_schema(con, database, schema)
    _progress("mode", "ok", branch="reset")
    _progress("drop", "running")
    dropped = []
    for table in ("charges", "charges_quarantine", "gate_runs"):
        con.execute(f"DROP TABLE IF EXISTS {qname(database, schema, table)}")
        dropped.append(table)
    _progress("drop", "ok", rows=len(dropped), effect=f"table:{database}.{schema}.*")
    return {"mode": "reset", "dropped": dropped}


# ---------------------------------------------------------------------------
# Entry point
# ---------------------------------------------------------------------------


def main() -> None:
    mode = os.environ.get("DCG_MODE", "load").strip().lower()
    database = os.environ.get("DCG_DATABASE", "my_db").strip() or "my_db"

    con = connect(database)
    try:
        if mode == "load":
            summary = run_load(con, database, SCHEMA, SAMPLE_CHARGES)
        elif mode == "replay":
            summary = run_replay(con, database, SCHEMA)
        elif mode == "reset":
            summary = run_reset(con, database, SCHEMA)
        else:
            raise SystemExit(f"unknown DCG_MODE: {mode!r}; use load, replay, or reset")
        print(f"[dcg-contract-gated-load] {mode}: {json.dumps(summary)}")
    finally:
        con.close()


def _self_check() -> None:
    """Offline smoke test: load, load again (idempotent), then replay."""
    import tempfile

    with tempfile.TemporaryDirectory() as tmp:
        os.environ["DCG_LOCAL_DUCKDB"] = os.path.join(tmp, "self_check.duckdb")
        database = "my_db"
        con = connect(database)
        try:
            first = run_load(con, database, SCHEMA, SAMPLE_CHARGES)
            assert first["loaded"] == 17, first
            assert first["quarantined"] == 7, first
            assert first["skipped"] == 0, first

            second = run_load(con, database, SCHEMA, SAMPLE_CHARGES)
            assert second["loaded"] == 0, second
            assert second["quarantined"] == 0, second
            assert second["skipped"] == len(SAMPLE_CHARGES), second

            replay = run_replay(con, database, SCHEMA)
            assert replay["replayed"] == 4, replay
            assert replay["still_failing"] == 3, replay
        finally:
            con.close()
            os.environ.pop("DCG_LOCAL_DUCKDB", None)
    print("motherduck-flight self-check passed")


if __name__ == "__main__":
    if "--self-check" in sys.argv:
        _self_check()
    else:
        try:
            main()
            print("@flight-run @flight ok exit=0", flush=True)
        except Exception:
            print("@flight-run @flight failed exit=1", flush=True)
            raise
