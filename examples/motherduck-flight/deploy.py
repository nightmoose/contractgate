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
import itertools
import json
import os
import pathlib
import re
import time
import urllib.error
import urllib.request
from typing import Any

try:
    import yaml
except ImportError:  # pragma: no cover - optional, used only as a parsing aid
    yaml = None

MCP_URL = "https://api.motherduck.com/mcp"
MCP_PROTOCOL_VERSION = "2025-03-26"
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


# ---------------------------------------------------------------------------
# Transport: MCP Streamable HTTP. The server requires an Accept header
# listing both media types, rejects requests without it (406), and may
# reply with an SSE body ("data: <json>" lines, last one wins) instead of
# a plain JSON body. It may also require an initialize handshake whose
# response carries an Mcp-Session-Id header that must be echoed on every
# later call.
# ---------------------------------------------------------------------------

_session_id: str | None = None
_initialized = False
_next_id = itertools.count(1)


def _headers() -> dict[str, str]:
    headers = {
        "Authorization": f"Bearer {_token()}",
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
    }
    if _session_id:
        headers["Mcp-Session-Id"] = _session_id
    return headers


def _rpc(method: str, params: dict[str, Any]) -> dict[str, Any]:
    """Send one JSON-RPC request and return the decoded response body.

    Updates the module-level session id from the response headers, if the
    server sent one.
    """
    global _session_id
    payload = {"jsonrpc": "2.0", "id": next(_next_id), "method": method, "params": params}
    request = urllib.request.Request(
        MCP_URL,
        data=json.dumps(payload).encode("utf-8"),
        method="POST",
        headers=_headers(),
    )
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            raw = response.read().decode("utf-8")
            content_type = response.headers.get("Content-Type", "")
            new_session_id = response.headers.get("Mcp-Session-Id")
    except urllib.error.HTTPError as err:
        body = err.read().decode("utf-8", "replace")
        raise SystemExit(f"{method} HTTP {err.code}: {body}")
    if new_session_id:
        _session_id = new_session_id
    if "text/event-stream" in content_type or raw.lstrip().startswith("data:"):
        data_lines = [line[len("data:") :].strip() for line in raw.splitlines() if line.startswith("data:")]
        raw = data_lines[-1] if data_lines else ""
    return json.loads(raw) if raw.strip() else {}


def _ensure_session() -> None:
    """Perform the MCP initialize handshake once, if the server wants one."""
    global _initialized
    if _initialized:
        return
    _initialized = True
    body = _rpc(
        "initialize",
        {
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": "dcg-motherduck-flight", "version": "1"},
        },
    )
    if "error" in body:
        raise SystemExit(f"initialize error: {body['error']}")


def mcp_call(tool_name: str, arguments: dict[str, Any]) -> Any:
    """Call one MCP tool and return its parsed result.

    The server replies with ``result.content[].text``. That text is usually
    JSON, but some tools (list_flights, list_dives, dive_query, ...) return
    YAML-ish plain text instead; falls back to the raw text when neither
    parses.
    """
    _ensure_session()
    body = _rpc("tools/call", {"name": tool_name, "arguments": arguments})
    if "error" in body:
        raise SystemExit(f"{tool_name} error: {body['error']}")
    result = body["result"]
    content = result.get("content") or []
    text = "\n".join(c.get("text", "") for c in content if isinstance(c, dict))
    if result.get("isError"):
        raise SystemExit(f"{tool_name} tool error: {text}")
    return _parse_tool_text(text)


# ---------------------------------------------------------------------------
# Result parsing helpers. Tool results come back as JSON, as YAML-ish text
# (e.g. "flights: []\ncount: 0\n..."), or as a list already. These helpers
# dig the shapes the operator commands need out of whichever one shows up,
# without ever raising on an unexpected shape.
# ---------------------------------------------------------------------------

_SCALAR_LINE_RE = re.compile(r"^([A-Za-z_][\w]*):\s*(.*)$")


def _coerce_scalar(value: str) -> Any:
    if value == "[]":
        return []
    if value in ("", "~", "null"):
        return None
    if value in ("true", "True"):
        return True
    if value in ("false", "False"):
        return False
    try:
        return int(value)
    except ValueError:
        pass
    try:
        return float(value)
    except ValueError:
        pass
    return value.strip("'\"")


def _parse_flat_yaml_ish(text: str) -> dict[str, Any] | None:
    """Best-effort parser for a flat "key: value" block, used only when
    PyYAML is unavailable. Bails out (returns None) on anything nested,
    so callers fall back to treating the text as opaque rather than
    silently misparsing it.
    """
    result: dict[str, Any] = {}
    for line in text.splitlines():
        if not line.strip():
            continue
        if line[:1] in " \t-":
            return None
        match = _SCALAR_LINE_RE.match(line)
        if not match:
            return None
        result[match.group(1)] = _coerce_scalar(match.group(2).strip())
    return result or None


def _parse_tool_text(text: str) -> Any:
    text = text.strip()
    if not text:
        return text
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        pass
    if yaml is not None:
        try:
            parsed = yaml.safe_load(text)
        except Exception:
            parsed = None
        if parsed is not None:
            return parsed
    else:
        parsed = _parse_flat_yaml_ish(text)
        if parsed is not None:
            return parsed
    return text


def _as_items(parsed: Any, list_key: str) -> list[Any]:
    """Pull a list of items out of a parsed tool result, whatever shape it
    came back in (a bare list, a dict with the expected key, or unparseable
    text — in which case there is nothing to iterate)."""
    if isinstance(parsed, list):
        return parsed
    if isinstance(parsed, dict):
        items = parsed.get(list_key)
        if isinstance(items, list):
            return items
    return []


def _extract_field(parsed: Any, *keys: str) -> Any:
    """Dig a field out of a tool result that might be a flat dict, a dict
    nested one level deeper (e.g. {"flight": {"id": ...}}), or free text
    containing "key: value" pairs."""
    if isinstance(parsed, dict):
        for key in keys:
            if key in parsed:
                return parsed[key]
        for value in parsed.values():
            if isinstance(value, dict):
                for key in keys:
                    if key in value:
                        return value[key]
    if isinstance(parsed, str):
        for key in keys:
            match = re.search(rf'["\']?{re.escape(key)}["\']?\s*[:=]\s*["\']?([\w.-]+)', parsed)
            if match:
                return match.group(1)
    return None


def _print_result(result: Any) -> None:
    if isinstance(result, (dict, list)):
        print(json.dumps(result, indent=2, default=str))
    else:
        print(result)


def _find_flight(name: str) -> dict[str, Any] | None:
    found = mcp_call("list_flights", {"keywords": name})
    for flight in _as_items(found, "flights"):
        if isinstance(flight, dict) and flight.get("name") == name:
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
        flight_id = _extract_field(created, "id", "flight_id")
        if not flight_id:
            raise SystemExit(f"create_flight: could not find an id in the response: {created!r}")
        print(f"Created Flight {FLIGHT_NAME} ({flight_id})")


def cmd_run(args: argparse.Namespace) -> None:
    existing = _find_flight(FLIGHT_NAME)
    if not existing:
        raise SystemExit(f"Flight {FLIGHT_NAME!r} not found; run 'deploy' first")
    flight_id = existing["id"]

    started = mcp_call("run_flight", {"id": flight_id, "config": {"DCG_MODE": args.mode}})
    run_number = _extract_field(started, "run_number")
    if run_number is None:
        raise SystemExit(f"run_flight: could not find a run_number in the response: {started!r}")
    print(f"Started run {run_number} (mode={args.mode})")

    deadline = time.monotonic() + POLL_TIMEOUT_SEC
    status = None
    while time.monotonic() < deadline:
        run = mcp_call("get_flight_run", {"id": flight_id, "run_number": run_number})
        status = _extract_field(run, "status")
        if status in TERMINAL_STATUSES:
            break
        time.sleep(POLL_INTERVAL_SEC)

    print(f"Run {run_number} status: {status}")
    logs = mcp_call("get_flight_logs", {"id": flight_id, "run_number": run_number, "limit": 60})
    tail = logs
    if isinstance(logs, dict):
        tail = logs.get("logs", logs)
    print("--- log tail ---")
    _print_result(tail)
    if status != "SUCCEEDED":
        raise SystemExit(f"run {run_number} did not succeed: {status}")


def cmd_verify(args: argparse.Namespace) -> None:
    database = args.database
    schema = "dcg_showcase"

    def q(sql: str) -> Any:
        # Every statement below is already fully qualified ("db"."schema".table),
        # so the dive_query tool just needs the database for context.
        return mcp_call("dive_query", {"sql": sql, "database": database})

    print("Row counts:")
    _print_result(q(f'SELECT COUNT(*) AS n FROM "{database}"."{schema}".charges'))
    _print_result(
        q(
            f'SELECT status, COUNT(*) AS n FROM "{database}"."{schema}".charges_quarantine '
            "GROUP BY status ORDER BY status"
        )
    )
    print("Violations by rule:")
    _print_result(
        q(
            f"SELECT first_violation_field AS field, first_violation_kind AS kind, COUNT(*) AS n "
            f'FROM "{database}"."{schema}".charges_quarantine GROUP BY 1, 2 ORDER BY n DESC'
        )
    )
    print("Recent gate runs:")
    _print_result(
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
    dives = _as_items(found, "dives")
    existing = next((d for d in dives if isinstance(d, dict) and d.get("title") == DIVE_TITLE), None)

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
        dive_id = _extract_field(created, "id", "dive_id")
        if not dive_id:
            raise SystemExit(f"save_dive: could not find an id in the response: {created!r}")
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
