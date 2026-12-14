"""Tests for the MotherDuck Flight showcase (examples/motherduck-flight/flight.py).

Runs entirely offline against a temporary local DuckDB file via
``DCG_LOCAL_DUCKDB`` — no MotherDuck token and no network access needed.
See also ``python flight.py --self-check`` for the same smoke test outside
pytest.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest

import flight

CATALOG_CONTRACT = (
    Path(__file__).resolve().parents[3] / "catalog" / "seeds" / "stripe-charges" / "contract.yaml"
)


def test_embedded_contract_matches_catalog():
    assert flight.CONTRACT_YAML == CATALOG_CONTRACT.read_text()


@pytest.fixture()
def con(tmp_path, monkeypatch):
    monkeypatch.setenv("DCG_LOCAL_DUCKDB", str(tmp_path / "showcase.duckdb"))
    monkeypatch.delenv("CONTRACTGATE_API_KEY", raising=False)
    monkeypatch.delenv("CONTRACTGATE_CONTRACT_ID", raising=False)
    connection = flight.connect("my_db")
    try:
        yield connection
    finally:
        connection.close()


def _quarantine_rows(connection, database="my_db", schema=flight.SCHEMA):
    rows = connection.execute(
        f"SELECT event_id, status, first_violation_field, first_violation_kind "
        f"FROM {flight.qname(database, schema, 'charges_quarantine')}"
    ).fetchall()
    return {r[0]: {"status": r[1], "field": r[2], "kind": r[3]} for r in rows}


def test_load_counts_and_reasons(con):
    summary = flight.run_load(con, "my_db", flight.SCHEMA, flight.SAMPLE_CHARGES)

    assert summary["checked"] == len(flight.SAMPLE_CHARGES) == 24
    assert summary["loaded"] == 17
    assert summary["quarantined"] == 7
    assert summary["skipped"] == 0

    by_id = _quarantine_rows(con)
    assert by_id["ch_b001"]["kind"] == "pattern_mismatch"
    assert by_id["ch_b001"]["field"] == "currency"
    assert by_id["ch_b002"]["kind"] == "range_violation"
    assert by_id["ch_b002"]["field"] == "amount"
    assert by_id["ch_b003"]["kind"] == "enum_violation"
    assert by_id["ch_b003"]["field"] == "status"
    assert by_id["ch_b004"]["kind"] == "missing_required_field"
    assert by_id["ch_b004"]["field"] == "created"
    assert by_id["ch_b006"]["kind"] == "type_mismatch"
    assert by_id["ch_b006"]["field"] == "amount"
    assert by_id["ch_b007"]["kind"] == "pattern_mismatch"
    assert by_id["ch_b007"]["field"] == "customer"
    assert by_id["sub_9f8e7d1a"]["kind"] == "pattern_mismatch"
    assert by_id["sub_9f8e7d1a"]["field"] == "id"
    assert all(row["status"] == "open" for row in by_id.values())

    gate_runs = con.execute(
        f"SELECT mode, checked, passed, quarantined FROM "
        f"{flight.qname('my_db', flight.SCHEMA, 'gate_runs')}"
    ).fetchall()
    assert gate_runs == [("load", 24, 17, 7)]


def test_load_twice_is_idempotent(con):
    first = flight.run_load(con, "my_db", flight.SCHEMA, flight.SAMPLE_CHARGES)
    second = flight.run_load(con, "my_db", flight.SCHEMA, flight.SAMPLE_CHARGES)

    assert first["loaded"] == 17
    assert first["quarantined"] == 7
    assert second["checked"] == 0
    assert second["loaded"] == 0
    assert second["quarantined"] == 0
    assert second["skipped"] == len(flight.SAMPLE_CHARGES)

    charge_count = con.execute(
        f"SELECT COUNT(*) FROM {flight.qname('my_db', flight.SCHEMA, 'charges')}"
    ).fetchone()[0]
    quarantine_count = con.execute(
        f"SELECT COUNT(*) FROM {flight.qname('my_db', flight.SCHEMA, 'charges_quarantine')}"
    ).fetchone()[0]
    assert charge_count == 17
    assert quarantine_count == 7


def test_replay_loads_fixable_and_leaves_unfixable(con):
    flight.run_load(con, "my_db", flight.SCHEMA, flight.SAMPLE_CHARGES)
    replay = flight.run_replay(con, "my_db", flight.SCHEMA)

    assert replay["checked"] == 7
    assert replay["replayed"] == 4
    assert replay["still_failing"] == 3

    by_id = _quarantine_rows(con)
    fixable = {"ch_b001", "ch_b003", "ch_b006", "ch_b007"}
    unfixable = {"ch_b002", "ch_b004", "sub_9f8e7d1a"}
    for event_id in fixable:
        assert by_id[event_id]["status"] == "replayed"
    for event_id in unfixable:
        assert by_id[event_id]["status"] == "still_failing"

    replayed_sources = con.execute(
        f"SELECT id, source FROM {flight.qname('my_db', flight.SCHEMA, 'charges')} "
        "WHERE source = 'replay' ORDER BY id"
    ).fetchall()
    assert [row[0] for row in replayed_sources] == sorted(fixable)

    # The fixed rows actually carry the repaired values.
    fixed_currency = con.execute(
        f"SELECT currency FROM {flight.qname('my_db', flight.SCHEMA, 'charges')} WHERE id = 'ch_b001'"
    ).fetchone()[0]
    assert fixed_currency == "usd"
    fixed_amount = con.execute(
        f"SELECT amount FROM {flight.qname('my_db', flight.SCHEMA, 'charges')} WHERE id = 'ch_b006'"
    ).fetchone()[0]
    assert fixed_amount == 3300

    # A second replay finds nothing left in 'open' status.
    again = flight.run_replay(con, "my_db", flight.SCHEMA)
    assert again["checked"] == 0


def test_producer_fix_only_touches_recognized_bugs():
    fixed = flight.producer_fix({"currency": "USD", "amount": "500", "status": "complete", "customer": "cust_x"})
    assert fixed == {"currency": "usd", "amount": 500, "status": "succeeded", "customer": "cus_x"}

    unchanged = flight.producer_fix({"amount": -1, "currency": "usd"})
    assert unchanged["amount"] == -1

    missing = flight.producer_fix({"currency": "usd"})
    assert "created" not in missing


def test_reset_drops_tables(con):
    flight.run_load(con, "my_db", flight.SCHEMA, flight.SAMPLE_CHARGES)
    summary = flight.run_reset(con, "my_db", flight.SCHEMA)
    assert summary == {
        "mode": "reset",
        "dropped": ["charges", "charges_quarantine", "gate_runs"],
    }
    tables = con.execute(
        "SELECT table_name FROM information_schema.tables WHERE table_schema = ?",
        [flight.SCHEMA],
    ).fetchall()
    assert tables == []


def test_quarantine_event_json_round_trips(con):
    flight.run_load(con, "my_db", flight.SCHEMA, flight.SAMPLE_CHARGES)
    raw = con.execute(
        f"SELECT event FROM {flight.qname('my_db', flight.SCHEMA, 'charges_quarantine')} "
        "WHERE event_id = 'ch_b001'"
    ).fetchone()[0]
    event = json.loads(raw)
    assert event["id"] == "ch_b001"
    assert event["currency"] == "USD"
