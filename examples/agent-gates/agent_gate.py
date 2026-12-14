#!/usr/bin/env python3
"""Mechanical self-check gates for AI agents.

Checks a status report, a "this is done" claim, or an outgoing
post/message against a DataContractGate contract before it reaches a
human or another agent. Depends only on the published ``contractgate``
SDK (which already pulls in PyYAML) and the standard library.

    pip install contractgate
    python3 agent_gate.py status  my_status.json
    python3 agent_gate.py done    my_claim.json --verify
    python3 agent_gate.py action  my_post.json

See README.md in this directory for the full quickstart and the
one-line curl-and-run invocation.
"""

from __future__ import annotations

import argparse
import ipaddress
import json
import os
import re
import socket
import sys
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple
from urllib.parse import urlparse

import yaml
from contractgate import Contract, ContractCompileError

SCRIPT_DIR = Path(__file__).resolve().parent
DEFAULT_CONTRACT_DIR = SCRIPT_DIR / "contracts"
DEFAULT_POLICY_PATH = SCRIPT_DIR / "policy.yaml"

CONTRACT_FILES = {
    "agent_status": "agent_status.yaml",
    "done_claim": "done_claim.yaml",
    "agent_action": "agent_action.yaml",
}


# ---------------------------------------------------------------------------
# Contract loading and result printing
# ---------------------------------------------------------------------------


# Raw GitHub path this file itself lives at, used only to fetch the
# contract YAMLs and policy.yaml when they aren't sitting next to this
# script — i.e. when someone curled just agent_gate.py on its own (see
# the one-liner in README.md). A normal checkout of this repo never
# triggers a network call here: the files are already on disk.
_RAW_BASE = "https://raw.githubusercontent.com/nightmoose/contractgate/main/examples/agent-gates"


def _fetch_raw(relative_path: str) -> str:
    req = urllib.request.Request(
        f"{_RAW_BASE}/{relative_path}", headers={"User-Agent": "agent-gate-cli"}
    )
    with urllib.request.urlopen(req, timeout=10) as resp:  # noqa: S310 (fixed https host)
        return resp.read().decode("utf-8")


def load_contract(name: str, contract_dir: Optional[Path]):
    directory = contract_dir or DEFAULT_CONTRACT_DIR
    path = directory / CONTRACT_FILES[name]
    if contract_dir is None and not path.exists():
        text = _fetch_raw(f"contracts/{CONTRACT_FILES[name]}")
    else:
        text = path.read_text()
    return Contract.from_yaml(text).compile()


@dataclass
class GateResult:
    passed: bool
    violations: List[Tuple[str, str, str]]  # (field, kind, message)

    def to_json(self) -> Dict[str, Any]:
        return {
            "passed": self.passed,
            "violations": [
                {"field": f, "kind": k, "message": m} for f, k, m in self.violations
            ],
        }


def print_result(label: str, result: GateResult, as_json: bool) -> None:
    if as_json:
        print(json.dumps(result.to_json(), indent=2))
        return
    print(f"{'PASS' if result.passed else 'FAIL'}  {label}")
    for field, kind, message in result.violations:
        print(f"  {field}\t{kind}\t{message}")


# ---------------------------------------------------------------------------
# X (Twitter) weighted length
# ---------------------------------------------------------------------------

_URL_RE = re.compile(r"https?://\S+")
X_URL_WEIGHT = 23
X_MAX_WEIGHTED_LENGTH = 280


def x_weighted_length(text: str) -> int:
    """X counts any http(s) URL as exactly 23 characters, no matter how
    long the real URL is, and every other character as itself."""
    urls = _URL_RE.findall(text)
    stripped = _URL_RE.sub("", text)
    return len(stripped) + X_URL_WEIGHT * len(urls)


# ---------------------------------------------------------------------------
# Markdown STATE.md status block parsing
# ---------------------------------------------------------------------------

_HEADING_RE = re.compile(r"^##[ \t]+(.*)$", re.MULTILINE)
_BLOCK_DATE_RE = re.compile(
    r"\((\d{4}-\d{2}-\d{2}),\s*(\d{1,2}):(\d{2})\s*(AM|PM)\s*ET\)", re.IGNORECASE
)
_END_STATE_RE = re.compile(
    r"^\s*(?:[*_]{0,2})(end state|status)(?:[*_]{0,2})\s*:", re.IGNORECASE | re.MULTILINE
)
_KV_RE = re.compile(
    r"^\s*(?:[*_]{0,2})(end state|status|summary|waiting on)(?:[*_]{0,2})\s*:\s*(.+?)\s*$",
    re.IGNORECASE | re.MULTILINE,
)
_OPEN_ITEMS_HEADER_RE = re.compile(
    r"^\s*(?:[*_]{0,2})open items(?:[*_]{0,2})\s*:?\s*$", re.IGNORECASE
)
_BULLET_RE = re.compile(r"^\s*[-*]\s+(.+?)\s*(?:\(owner:\s*(.+?)\))?\s*$", re.IGNORECASE)
_AGENT_RE = re.compile(r"^\s*(?:[#*_]{0,2})agent(?:[*_]{0,2})\s*:\s*(.+?)\s*$", re.IGNORECASE | re.MULTILINE)


def _us_eastern_offset(date_str: str) -> str:
    """``-04:00`` (EDT) or ``-05:00`` (EST) for a ``YYYY-MM-DD`` date,
    using the US rule: DST runs from the second Sunday in March to the
    first Sunday in November."""
    year, month, day = (int(p) for p in date_str.split("-"))
    dt = datetime(year, month, day)

    def nth_sunday(y: int, m: int, n: int) -> datetime:
        first_of_month = datetime(y, m, 1)
        first_sunday = 1 + (6 - first_of_month.weekday()) % 7
        return datetime(y, m, first_sunday + 7 * (n - 1))

    dst_start = nth_sunday(year, 3, 2)
    dst_end = nth_sunday(year, 11, 1)
    return "-04:00" if dst_start <= dt < dst_end else "-05:00"


def parse_markdown_status(text: str, agent_override: Optional[str] = None) -> Dict[str, Any]:
    """Turn the LAST status block of a STATE.md-shaped markdown file into
    the status JSON shape ``agent_status.yaml`` expects.

    Expected shape, tolerant of exact spacing and bold/italic markup::

        ## <any title> (YYYY-MM-DD, H:MM AM/PM ET)
        End state: DONE|UNFINISHED|CANNOT FINISH
        Summary: <text>
        Open items:
        - <text> (owner: <owner>)
        Waiting on: <text>            # optional

    A "## " heading starts a block; the LAST one that contains an
    "End state:" (or "Status:") line wins — earlier blocks are history
    the gate doesn't need to re-check. ``Agent: <name>`` may appear
    anywhere in the file (a top-of-file line is the usual place) and is
    attached to whichever block is picked, unless ``agent_override`` is
    given.
    """
    headings = list(_HEADING_RE.finditer(text))
    if not headings:
        raise ValueError("no '## ' heading found; expected a STATE.md-shaped status block")

    chosen_body = None
    chosen_heading = None
    for i, heading in enumerate(headings):
        start = heading.end()
        end = headings[i + 1].start() if i + 1 < len(headings) else len(text)
        body = text[start:end]
        if _END_STATE_RE.search(body):
            chosen_body, chosen_heading = body, heading.group(1)

    if chosen_body is None:
        raise ValueError("no '## ' block has an 'End state:' (or 'Status:') line")

    date_match = _BLOCK_DATE_RE.search(chosen_heading)
    if not date_match:
        raise ValueError(
            f"heading {chosen_heading!r} has no '(YYYY-MM-DD, H:MM AM/PM ET)' date"
        )
    date_s, hour_s, minute_s, ampm = date_match.groups()
    hour = int(hour_s) % 12
    if ampm.upper() == "PM":
        hour += 12
    date_et = f"{date_s}T{hour:02d}:{minute_s}:00{_us_eastern_offset(date_s)}"

    end_state = None
    summary = None
    waiting_on = None
    for m in _KV_RE.finditer(chosen_body):
        key, value = m.group(1).lower(), m.group(2).strip()
        if key in ("end state", "status"):
            end_state = value
        elif key == "summary":
            summary = value
        elif key == "waiting on":
            waiting_on = value

    open_items: List[Dict[str, Any]] = []
    in_items = False
    for line in chosen_body.splitlines():
        if _OPEN_ITEMS_HEADER_RE.match(line):
            in_items = True
            continue
        if not in_items:
            continue
        if line.strip() == "":
            continue
        bullet = _BULLET_RE.match(line)
        if not bullet:
            in_items = False
            continue
        item_text, owner = bullet.group(1), bullet.group(2)
        item: Dict[str, Any] = {"text": item_text}
        if owner:
            item["owner"] = owner
        open_items.append(item)

    agent = agent_override
    if agent is None:
        agent_match = _AGENT_RE.search(text)
        if agent_match:
            agent = agent_match.group(1)

    status: Dict[str, Any] = {"date_et": date_et, "open_items": open_items}
    if agent is not None:
        status["agent"] = agent
    if end_state is not None:
        status["end_state"] = end_state
    if summary is not None:
        status["summary"] = summary
    if waiting_on is not None:
        status["waiting_on"] = waiting_on
    return status


# ---------------------------------------------------------------------------
# Staleness (CLI-level, configurable threshold)
# ---------------------------------------------------------------------------


def _parse_rfc3339(value: str) -> Optional[float]:
    try:
        dt = datetime.fromisoformat(value)
    except ValueError:
        return None
    if dt.tzinfo is None:
        return None
    return dt.timestamp()


def _parse_now(value: str) -> float:
    try:
        return float(value)
    except ValueError:
        pass
    ts = _parse_rfc3339(value)
    if ts is not None:
        return ts
    raise ValueError(f"--now must be unix seconds or an RFC3339 timestamp, got {value!r}")


def _check_staleness(
    date_et: Any, now: float, max_age_hours: float
) -> Optional[Tuple[str, str, str]]:
    """The contract's own ``freshness`` quality rule is fixed at 24h (the
    engine-level backstop, see agent_status.yaml). This is a second,
    CLI-configurable check on top of it via ``--max-age-hours`` — it can
    only make the effective window tighter than 24h, not looser, since
    the contract's rule still runs and still rejects anything over 24h."""
    if not isinstance(date_et, str):
        return None
    ts = _parse_rfc3339(date_et)
    if ts is None:
        return None  # the contract's own pattern/type check already covers this
    age_hours = (now - ts) / 3600.0
    if age_hours > max_age_hours:
        return (
            "date_et",
            "freshness_violation",
            f"status is {age_hours:.1f}h old, over the --max-age-hours limit of {max_age_hours}",
        )
    return None


# ---------------------------------------------------------------------------
# `status` command
# ---------------------------------------------------------------------------


def _looks_like_json(text: str) -> bool:
    stripped = text.lstrip()
    return stripped[:1] in ("{", "[")


def cmd_status(args: argparse.Namespace) -> int:
    text = Path(args.file).read_text()
    if _looks_like_json(text):
        event = json.loads(text)
    else:
        event = parse_markdown_status(text, agent_override=args.agent)

    contract = load_contract("agent_status", args.contract)
    now = _parse_now(args.now) if args.now else time.time()
    result = contract.validate(event, now=now)
    violations = [(v.field, v.kind.value, v.message) for v in result.violations]

    stale = _check_staleness(event.get("date_et"), now, args.max_age_hours)
    if stale:
        violations.append(stale)

    gate_result = GateResult(passed=not violations, violations=violations)
    print_result(args.file, gate_result, args.json)
    return 0 if gate_result.passed else 1


# ---------------------------------------------------------------------------
# `done` command
# ---------------------------------------------------------------------------

GITHUB_API = "https://api.github.com"


def _github_headers() -> Dict[str, str]:
    headers = {"Accept": "application/vnd.github+json", "User-Agent": "agent-gate-cli"}
    token = os.environ.get("GITHUB_TOKEN")
    if token:
        headers["Authorization"] = f"Bearer {token}"
    return headers


def _github_get(path: str) -> Tuple[int, Any]:
    req = urllib.request.Request(f"{GITHUB_API}{path}", headers=_github_headers())
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:  # noqa: S310 (fixed https host)
            return resp.status, json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        try:
            body = json.loads(e.read().decode("utf-8"))
        except Exception:
            body = None
        return e.code, body
    except urllib.error.URLError as e:
        return 0, str(e.reason)


def _verify_commit_exists(repo: str, sha: str) -> Optional[str]:
    status, _ = _github_get(f"/repos/{repo}/commits/{sha}")
    if status == 200:
        return None
    return f"commit {sha} not found on {repo} (GitHub returned {status})"


def _verify_branch_contains(repo: str, branch: str, sha: str) -> Optional[str]:
    status, body = _github_get(f"/repos/{repo}/compare/{branch}...{sha}")
    if status != 200 or not isinstance(body, dict):
        return f"could not compare {branch}...{sha} on {repo} (GitHub returned {status})"
    if body.get("status") not in ("identical", "behind"):
        return f"commit {sha} is not on branch {branch} of {repo} (compare status: {body.get('status')})"
    return None


def _refuse_unsafe_host(host: str) -> Optional[str]:
    try:
        infos = socket.getaddrinfo(host, None)
    except socket.gaierror as e:
        return f"could not resolve host {host!r}: {e}"
    for info in infos:
        ip = ipaddress.ip_address(info[4][0])
        if ip.is_private or ip.is_loopback or ip.is_link_local or ip.is_reserved or ip.is_multicast:
            return f"host {host!r} resolves to a private/loopback address ({ip}); refused"
    return None


def _verify_url_reachable(url: str) -> Optional[str]:
    parsed = urlparse(url)
    if parsed.scheme != "https":
        return f"evidence url {url!r} must use https"
    if not parsed.hostname:
        return f"evidence url {url!r} has no host"
    unsafe = _refuse_unsafe_host(parsed.hostname)
    if unsafe:
        return f"evidence url {url!r}: {unsafe}"

    for method in ("HEAD", "GET"):
        req = urllib.request.Request(url, method=method, headers={"User-Agent": "agent-gate-cli"})
        try:
            with urllib.request.urlopen(req, timeout=10) as resp:  # noqa: S310 (https-only, checked above)
                if resp.status == 200:
                    return None
                return f"evidence url {url!r} returned HTTP {resp.status}"
        except urllib.error.HTTPError as e:
            if method == "HEAD":
                continue  # some servers reject HEAD; fall back to GET
            return f"evidence url {url!r} returned HTTP {e.code}"
        except urllib.error.URLError as e:
            return f"evidence url {url!r} unreachable: {e.reason}"
    return f"evidence url {url!r} did not return HTTP 200"


def _verify_done_evidence(evidence: Dict[str, Any]) -> List[Tuple[str, str, str]]:
    violations: List[Tuple[str, str, str]] = []
    repo, sha = evidence["repo"], evidence["commit_sha"]

    commit_err = _verify_commit_exists(repo, sha)
    if commit_err:
        violations.append(("evidence.commit_sha", "evidence_not_verified", commit_err))

    branch = evidence.get("branch")
    if branch and not commit_err:
        branch_err = _verify_branch_contains(repo, branch, sha)
        if branch_err:
            violations.append(("evidence.branch", "evidence_not_verified", branch_err))

    url = evidence.get("url")
    if url:
        url_err = _verify_url_reachable(url)
        if url_err:
            violations.append(("evidence.url", "evidence_not_verified", url_err))

    if evidence.get("test_result") != "passed":
        violations.append(
            ("evidence.test_result", "evidence_not_verified", "test_result is not 'passed'")
        )
    elif evidence.get("tests_passed") != evidence.get("tests_total"):
        violations.append((
            "evidence.tests_passed",
            "evidence_not_verified",
            f"tests_passed ({evidence.get('tests_passed')}) != tests_total ({evidence.get('tests_total')})",
        ))
    return violations


def cmd_done(args: argparse.Namespace) -> int:
    contract = load_contract("done_claim", args.contract)
    event = json.loads(Path(args.file).read_text())
    result = contract.validate(event)
    violations = [(v.field, v.kind.value, v.message) for v in result.violations]

    if args.verify and not violations:
        violations.extend(_verify_done_evidence(event["evidence"]))

    gate_result = GateResult(passed=not violations, violations=violations)
    print_result(args.file, gate_result, args.json)
    return 0 if gate_result.passed else 1


# ---------------------------------------------------------------------------
# `action` command
# ---------------------------------------------------------------------------


def _load_policy(path: Optional[Path]) -> Dict[str, Any]:
    target = path or DEFAULT_POLICY_PATH
    if target.exists():
        raw = yaml.safe_load(target.read_text()) or {}
    elif path is None:
        # Same curl-one-liner fallback as load_contract(): fetch the
        # bundled default policy when it isn't on disk next to this script.
        raw = yaml.safe_load(_fetch_raw("policy.yaml")) or {}
    else:
        raw = {}
    return {
        "allowed_sender_domains": list(raw.get("allowed_sender_domains") or []),
        "required_tags": list(raw.get("required_tags") or []),
    }


def _check_action_policy(event: Dict[str, Any], policy: Dict[str, Any]) -> List[Tuple[str, str, str]]:
    violations: List[Tuple[str, str, str]] = []
    channel = event.get("channel")
    text = event.get("text") or ""

    if channel == "x":
        length = x_weighted_length(text)
        if length > X_MAX_WEIGHTED_LENGTH:
            violations.append((
                "text",
                "policy_violation",
                f"X post is {length} weighted characters, over the {X_MAX_WEIGHTED_LENGTH} limit "
                f"(URLs count as {X_URL_WEIGHT})",
            ))

    present = set(event.get("required_tags") or [])
    missing = [t for t in policy["required_tags"] if t not in present]
    if missing:
        violations.append((
            "required_tags",
            "policy_violation",
            f"missing required tag(s): {', '.join(missing)}",
        ))

    sender = event.get("from") or ""
    domain = sender.rsplit("@", 1)[-1].lower() if "@" in sender else sender.lower()
    allowed = {d.lower() for d in policy["allowed_sender_domains"]}
    if allowed and domain not in allowed:
        violations.append((
            "from",
            "policy_violation",
            f"sender domain {domain!r} is not in the allowed sender list",
        ))
    return violations


def cmd_action(args: argparse.Namespace) -> int:
    contract = load_contract("agent_action", args.contract)
    event = json.loads(Path(args.file).read_text())
    result = contract.validate(event)
    violations = [(v.field, v.kind.value, v.message) for v in result.violations]

    policy = _load_policy(args.policy)
    violations.extend(_check_action_policy(event, policy))

    gate_result = GateResult(passed=not violations, violations=violations)
    print_result(args.file, gate_result, args.json)
    return 0 if gate_result.passed else 1


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def build_parser() -> argparse.ArgumentParser:
    common = argparse.ArgumentParser(add_help=False)
    common.add_argument(
        "--contract", type=Path, default=None,
        help="directory holding the contract YAMLs (default: next to this script)",
    )
    common.add_argument("--json", action="store_true", help="machine-readable JSON output")

    parser = argparse.ArgumentParser(
        prog="agent_gate.py",
        description="Check an agent's status report, done-claim or outgoing post against a contract.",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_status = sub.add_parser(
        "status", parents=[common], help="check a status report (JSON or a STATE.md markdown block)"
    )
    p_status.add_argument("file")
    p_status.add_argument("--max-age-hours", type=float, default=24.0)
    p_status.add_argument("--agent", default=None, help="supply/override the agent name for a markdown file")
    p_status.add_argument("--now", default=None, help="pin the clock (unix seconds or RFC3339); default: now")
    p_status.set_defaults(func=cmd_status)

    p_done = sub.add_parser(
        "done", parents=[common], help="check a done-claim; --verify checks the evidence is real"
    )
    p_done.add_argument("file")
    p_done.add_argument("--verify", action="store_true", help="check the commit, branch, url and test result")
    p_done.set_defaults(func=cmd_done)

    p_action = sub.add_parser(
        "action", parents=[common], help="check an outgoing post/message against the contract and policy"
    )
    p_action.add_argument("file")
    p_action.add_argument("--policy", type=Path, default=None, help="policy YAML (default: policy.yaml next to this script)")
    p_action.set_defaults(func=cmd_action)

    return parser


def main(argv: Optional[List[str]] = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        return args.func(args)
    except (FileNotFoundError, ContractCompileError, ValueError, KeyError) as e:
        print(f"usage error: {e}", file=sys.stderr)
        return 2
    except json.JSONDecodeError as e:
        print(f"usage error: invalid JSON in {args.file!r}: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
