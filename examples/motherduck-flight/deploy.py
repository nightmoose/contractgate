#!/usr/bin/env python3
"""Operator script: deploy, run, verify, and publish the Dive for the
DataContractGate MotherDuck Flight showcase.

Talks to the MotherDuck remote MCP server (``https://api.motherduck.com/mcp``,
JSON-RPC ``tools/call``) over HTTPS. Reads the bearer token from
``MOTHERDUCK_TOKEN`` and never prints or logs it.

Subcommands:

    python deploy.py deploy            # create or update the Flight
    python deploy.py run --mode load   # trigger a run, poll it, print logs
    python deploy.py run --mode replay
    python deploy.py run --mode reset
    python deploy.py verify            # row counts + violations by kind
    python deploy.py dive              # create or update the Dive

Nothing here runs locally against real MotherDuck during development; this
script is for the operator to run by hand.
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import time
import urllib.error
import urllib.request
from typing import Any

MCP_URL = "https://api.motherduck.com/mcp"
FLIGHT_NAME = "dcg-contract-gated-load"
DIVE_TITLE = "DataContractGate quarantine board"
ROOT = pathlib.Path(__file__).resolve().parent
DEFAULT_DATABASE = "my_db"
POLL_INTERVAL_SEC = 3
POLL_TIMEOUT_SEC = 280
TERMINAL_STATUSES = {"SUCCEEDED", "FAILED", "CANCELLED"}

# Smallest runner size: this Flight loads ~24 sample rows and needs no more
# than that, and it keeps the demo working on a MotherDuck Lite plan whose
# allowed sizes may not include this organization's larger F16 default.
FLIGHT_INSTANCE_TYPE = "F4"

# Node ids match the @flight-run lines flight.py emits for each mode branch
# (see flight.py's "Run progress" section). Keep the two in sync: a node id
# logged but absent here, or vice versa, shows up as a drift warning.
FLIGHT_CHART = """\
flowchart TD
  mode{DCG_MODE}:::switch
  mode -->|load| validate_load[Validate against contract]:::check
  validate_load --> load_pass[Load passing rows]:::load
  validate_load --> quarantine_fail[Quarantine failing rows]:::load
  mode -->|replay| fix[Apply producer_fix]:::transform
  fix --> validate_replay[Re-validate fixed rows]:::check
  validate_replay --> load_replay[Load now-passing rows]:::load
  validate_replay --> mark_failing[Mark still-failing rows]:::load
  mode -->|reset| drop[Drop showcase tables]:::load
"""


def _token() -> str:
    token = os.environ.get("MOTHERDUCK_TOKEN")
    if not token:
        raise SystemExit("MOTHERDUCK_TOKEN is not set")
    return token


def mcp_call(tool_name: str, arguments: dict[str, Any]) -> Any:
    """Call one MCP tool and return its parsed result.

    The server replies with ``result.content[].text``, usually JSON text.
    Falls back to the raw text when it is not JSON.
    """
    payload = {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": tool_name, "arguments": arguments},
    }
    request = urllib.request.Request(
        MCP_URL,
        data=json.dumps(payload).encode("utf-8"),
        method="POST",
        headers={
            "Authorization": f"Bearer {_token()}",
            "Content-Type": "application/json",
            "Accept": "application/json",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            body = json.loads(response.read().decode("utf-8"))
    except urllib.error.HTTPError as err:
        raise SystemExit(f"{tool_name} HTTP {err.code}: {err.read().decode('utf-8', 'replace')}")
    if "error" in body:
        raise SystemExit(f"{tool_name} error: {body['error']}")
    content = body["result"]["content"]
    text = content[0]["text"] if content else ""
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return text


def _find_flight(name: str) -> dict[str, Any] | None:
    found = mcp_call("list_flights", {"keywords": name})
    flights = found if isinstance(found, list) else found.get("flights", [])
    for flight in flights:
        if flight.get("name") == name:
            return flight
    return None


def cmd_deploy(args: argparse.Namespace) -> None:
    source_code = (ROOT / "flight.py").read_text()
    requirements_txt = (ROOT / "requirements.txt").read_text()
    config = {"DCG_MODE": "load", "DCG_DATABASE": args.database}

    existing = _find_flight(FLIGHT_NAME)
    if existing:
        flight_id = existing["id"]
        mcp_call(
            "update_flight",
            {
                "id": flight_id,
                "source_code": source_code,
                "requirements_txt": requirements_txt,
                "config": config,
                "max_runtime_sec": 300,
                "instance_type": FLIGHT_INSTANCE_TYPE,
                "metadata": {"chart": FLIGHT_CHART},
            },
        )
        print(f"Updated Flight {FLIGHT_NAME} ({flight_id})")
    else:
        created = mcp_call(
            "create_flight",
            {
                "name": FLIGHT_NAME,
                "source_code": source_code,
                "requirements_txt": requirements_txt,
                "config": config,
                "max_runtime_sec": 300,
                "instance_type": FLIGHT_INSTANCE_TYPE,
                "metadata": {"chart": FLIGHT_CHART},
                # No schedule_cron: on-demand only.
            },
        )
        flight_id = created["id"]
        print(f"Created Flight {FLIGHT_NAME} ({flight_id})")


def cmd_run(args: argparse.Namespace) -> None:
    existing = _find_flight(FLIGHT_NAME)
    if not existing:
        raise SystemExit(f"Flight {FLIGHT_NAME!r} not found; run 'deploy' first")
    flight_id = existing["id"]

    started = mcp_call("run_flight", {"id": flight_id, "config": {"DCG_MODE": args.mode}})
    run_number = started["run_number"]
    print(f"Started run {run_number} (mode={args.mode})")

    deadline = time.monotonic() + POLL_TIMEOUT_SEC
    status = None
    while time.monotonic() < deadline:
        run = mcp_call("get_flight_run", {"id": flight_id, "run_number": run_number})
        status = run.get("status")
        if status in TERMINAL_STATUSES:
            break
        time.sleep(POLL_INTERVAL_SEC)

    print(f"Run {run_number} status: {status}")
    logs = mcp_call("get_flight_logs", {"id": flight_id, "run_number": run_number, "limit": 60})
    tail = logs.get("logs") if isinstance(logs, dict) else logs
    print("--- log tail ---")
    print(tail)
    if status != "SUCCEEDED":
        raise SystemExit(f"run {run_number} did not succeed: {status}")


def cmd_verify(args: argparse.Namespace) -> None:
    database = args.database
    schema = "dcg_showcase"

    def q(sql: str) -> Any:
        # Every statement below is already fully qualified ("db"."schema".table),
        # so no extra database/context argument is needed for the query tool.
        return mcp_call("query", {"sql": sql})

    print("Row counts:")
    print(q(f'SELECT COUNT(*) AS n FROM "{database}"."{schema}".charges'))
    print(
        q(
            f'SELECT status, COUNT(*) AS n FROM "{database}"."{schema}".charges_quarantine '
            "GROUP BY status ORDER BY status"
        )
    )
    print("Violations by rule:")
    print(
        q(
            f"SELECT first_violation_field AS field, first_violation_kind AS kind, COUNT(*) AS n "
            f'FROM "{database}"."{schema}".charges_quarantine GROUP BY 1, 2 ORDER BY n DESC'
        )
    )
    print("Recent gate runs:")
    print(
        q(
            f'SELECT mode, started_at, checked, passed, quarantined, replayed '
            f'FROM "{database}"."{schema}".gate_runs ORDER BY started_at DESC LIMIT 10'
        )
    )


def cmd_dive(args: argparse.Namespace) -> None:
    flight = _find_flight(FLIGHT_NAME)
    if not flight:
        raise SystemExit(f"Flight {FLIGHT_NAME!r} not found; run 'deploy' first")
    flight_id = flight["id"]

    content = (ROOT / "dive.jsx").read_text()
    content = content.replace("__FLIGHT_ID__", flight_id).replace("__DATABASE__", args.database)

    found = mcp_call("list_dives", {"keywords": DIVE_TITLE})
    dives = found if isinstance(found, list) else found.get("dives", [])
    existing = next((d for d in dives if d.get("title") == DIVE_TITLE), None)

    description = (
        "Loaded vs. quarantined Stripe-style charge events, violations by rule, "
        "quarantine reasons, and a replay path for fixable rows."
    )
    if existing:
        dive_id = existing["id"]
        mcp_call(
            "update_dive",
            {"id": dive_id, "title": DIVE_TITLE, "description": description, "content": content},
        )
        print(f"Updated Dive {DIVE_TITLE!r} ({dive_id})")
    else:
        created = mcp_call(
            "save_dive", {"title": DIVE_TITLE, "description": description, "content": content}
        )
        dive_id = created["id"]
        print(f"Created Dive {DIVE_TITLE!r} ({dive_id})")
    print(f"https://app.motherduck.com/dives/{dive_id}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    deploy_parser = sub.add_parser("deploy", help="create or update the Flight")
    deploy_parser.add_argument("--database", default=DEFAULT_DATABASE)
    deploy_parser.set_defaults(func=cmd_deploy)

    run_parser = sub.add_parser("run", help="trigger a run and poll it to completion")
    run_parser.add_argument("--mode", choices=["load", "replay", "reset"], required=True)
    run_parser.set_defaults(func=cmd_run)

    verify_parser = sub.add_parser("verify", help="print row counts and violations by kind")
    verify_parser.add_argument("--database", default=DEFAULT_DATABASE)
    verify_parser.set_defaults(func=cmd_verify)

    dive_parser = sub.add_parser("dive", help="create or update the Dive")
    dive_parser.add_argument("--database", default=DEFAULT_DATABASE)
    dive_parser.set_defaults(func=cmd_dive)

    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
