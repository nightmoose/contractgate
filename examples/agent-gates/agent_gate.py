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
import http.client
import ipaddress
import json
import os
import re
import socket
import ssl
import sys
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple
import urllib.parse
from urllib.parse import urljoin, urlparse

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

# A status file, claim, or post bigger than this is refused before it is
# parsed. The public playground the try page uses is 64 KiB; the CLI bound
# is larger because a STATE.md can carry history above the last block.
MAX_INPUT_BYTES = 1_048_576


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
# Real status files put the result in the heading itself:
#   ## END STATE (2026-12-14, 12:50 PM ET): UNFINISHED (still open)
# The date and the ET clock live in that heading. The body is `- ` lines,
# not a separate "End state:" row. "CANNOT FINISH" has to be tried before
# the shorter state names.
_HEADING_STATE_RE = re.compile(
    r"^(?:[*_]{0,2})(?:end state|status)(?:[*_]{0,2})\s+"
    r"\(\d{4}-\d{2}-\d{2},\s*\d{1,2}:\d{2}\s*(?:AM|PM)\s*ET\)\s*:\s*"
    r"(CANNOT FINISH|UNFINISHED|DONE)\b(?P<rest>.*)$",
    re.IGNORECASE,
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


def _heading_note(rest: str) -> Optional[str]:
    """Trailing text after the state word in an END STATE heading.

    ``UNFINISHED (still open)`` and ``UNFINISHED — still open`` both
    become ``still open``. Empty remainder means the block has no
    summary of its own.
    """
    text = rest.strip().strip("*_")
    if not text:
        return None
    if text.startswith("(") and text.endswith(")") and text.count("(") == 1:
        text = text[1:-1].strip()
    else:
        text = re.sub(r"^[—–:\-]+\s*", "", text).strip()
    return text or None


def parse_markdown_status(text: str, agent_override: Optional[str] = None) -> Dict[str, Any]:
    """Turn the LAST status block of a STATE.md-shaped markdown file into
    the status JSON shape ``agent_status.yaml`` expects.

    Either of these shapes works. Spacing and bold/italic markup are
    tolerated. The LAST status block wins; earlier blocks are history.

    Separate lines under the heading::

        ## <any title> (YYYY-MM-DD, H:MM AM/PM ET)
        End state: DONE|UNFINISHED|CANNOT FINISH
        Summary: <text>
        Open items:
        - <text> (owner: <owner>)
        Waiting on: <text>            # optional

    Or the result and the clock live in the heading, with ``- `` lines
    under it and no "Open items:" header::

        ## END STATE (YYYY-MM-DD, H:MM AM/PM ET): UNFINISHED (optional note)
        - <text> (owner: <owner>)

    The parenthetical (or other trailing text) after the state word is
    the summary when the block has no ``Summary:`` line.
    ``Agent: <name>`` may appear anywhere in the file (a top-of-file line
    is the usual place) and is attached to whichever block is picked,
    unless ``agent_override`` is given.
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
        heading_text = heading.group(1).strip()
        if _HEADING_STATE_RE.match(heading_text) or _END_STATE_RE.search(body):
            chosen_body, chosen_heading = body, heading_text

    if chosen_body is None:
        raise ValueError(
            "no '## ' block has an 'End state:' line or an "
            "'END STATE (YYYY-MM-DD, H:MM AM/PM ET): STATE' heading"
        )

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

    heading_state = _HEADING_STATE_RE.match(chosen_heading)
    if heading_state is not None:
        if end_state is None:
            end_state = heading_state.group(1).upper()
        if summary is None:
            summary = _heading_note(heading_state.group("rest"))

    has_items_header = any(
        _OPEN_ITEMS_HEADER_RE.match(line) for line in chosen_body.splitlines()
    )
    # A heading-shaped block has no "Open items:" header. Every `- ` line
    # in the body is an item. The line-oriented form still requires the
    # header, so a stray bullet in the summary is not an item.
    loose_bullets = heading_state is not None and not has_items_header

    open_items: List[Dict[str, Any]] = []
    in_items = loose_bullets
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
            if loose_bullets:
                continue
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


def _read_user_text(path: str) -> str:
    """Read a gate input from a file, or from stdin when ``path`` is ``-``."""
    if path == "-":
        data = sys.stdin.buffer.read(MAX_INPUT_BYTES + 1)
        if len(data) > MAX_INPUT_BYTES:
            raise ValueError(f"input is larger than {MAX_INPUT_BYTES} bytes")
        return data.decode("utf-8")
    file_path = Path(path)
    size = file_path.stat().st_size
    if size > MAX_INPUT_BYTES:
        raise ValueError(f"{path} is larger than {MAX_INPUT_BYTES} bytes")
    return file_path.read_text()


def cmd_status(args: argparse.Namespace) -> int:
    text = _read_user_text(args.file)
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
_GITHUB_WEB_HOSTS = {"github.com", "www.github.com"}
# RFC 2544 benchmarking range. Python treats it as private. Some proxies
# and fake-ip DNS resolvers answer every lookup with an address in here
# and then carry the real connection themselves.
_BENCHMARK_NET = ipaddress.ip_network("198.18.0.0/15")
# Shared address space (CGNAT, and some overlay networks). Not a public
# target. Python 3.12's is_private does not include it.
_CGNAT_NET = ipaddress.ip_network("100.64.0.0/10")
_GITHUB_PART = re.compile(r"[A-Za-z0-9_.-]{1,100}")
_REDIRECT_CODES = {301, 302, 303, 307, 308}
_MAX_REDIRECTS = 3


def _github_headers() -> Dict[str, str]:
    headers = {"Accept": "application/vnd.github+json", "User-Agent": "agent-gate-cli"}
    token = os.environ.get("GITHUB_TOKEN")
    if token:
        headers["Authorization"] = f"Bearer {token}"
    return headers


class _StopRedirect(urllib.request.HTTPRedirectHandler):
    """Refuse to follow redirects. A 3xx must be checked again by the caller
    so a public URL cannot bounce the request at a loopback or metadata
    address, and so a GitHub token is not replayed onto another host."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):  # noqa: ARG002
        raise urllib.error.HTTPError(newurl, code, msg, headers, fp)


def _opener_no_redirect() -> urllib.request.OpenerDirector:
    return urllib.request.build_opener(_StopRedirect)


def _github_get(path: str) -> Tuple[int, Any]:
    if not path.startswith("/") or path.startswith("//") or "\\" in path:
        return 0, "refused github api path"
    req = urllib.request.Request(f"{GITHUB_API}{path}", headers=_github_headers())
    try:
        with _opener_no_redirect().open(req, timeout=10) as resp:  # noqa: S310 (fixed https host)
            raw = resp.read(MAX_INPUT_BYTES + 1)
            if len(raw) > MAX_INPUT_BYTES:
                return 0, "github api response too large"
            return resp.status, json.loads(raw.decode("utf-8"))
    except urllib.error.HTTPError as e:
        try:
            raw = e.read(MAX_INPUT_BYTES + 1)
            body = json.loads(raw.decode("utf-8")) if len(raw) <= MAX_INPUT_BYTES else None
        except Exception:
            body = None
        return e.code, body
    except urllib.error.URLError as e:
        return 0, str(e.reason)


def _dotty(part: str) -> bool:
    return set(part) <= {"."}


def _quote_repo(repo: str) -> str:
    parts = repo.split("/")
    if (
        len(parts) != 2
        or any(_GITHUB_PART.fullmatch(p) is None or _dotty(p) for p in parts)
    ):
        raise ValueError(f"refused repo {repo!r}")
    return "/".join(urllib.parse.quote(p, safe="") for p in parts)


def _quote_ref(ref: str) -> str:
    if not ref or len(ref) > 250:
        raise ValueError(f"refused ref {ref!r}")
    parts = ref.split("/")
    if any(_GITHUB_PART.fullmatch(p) is None or _dotty(p) for p in parts):
        raise ValueError(f"refused ref {ref!r}")
    return "/".join(urllib.parse.quote(p, safe="") for p in parts)


def _quote_sha(sha: str) -> str:
    if re.fullmatch(r"[0-9a-fA-F]{7,40}", sha) is None:
        raise ValueError(f"refused commit sha {sha!r}")
    return sha.lower()


def _verify_commit_exists(repo: str, sha: str) -> Optional[str]:
    try:
        path = f"/repos/{_quote_repo(repo)}/commits/{_quote_sha(sha)}"
    except ValueError as e:
        return str(e)
    status, _ = _github_get(path)
    if status == 200:
        return None
    return f"commit {sha} not found on {repo} (GitHub returned {status})"


def _verify_branch_contains(repo: str, branch: str, sha: str) -> Optional[str]:
    try:
        path = f"/repos/{_quote_repo(repo)}/compare/{_quote_ref(branch)}...{_quote_sha(sha)}"
    except ValueError as e:
        return str(e)
    status, body = _github_get(path)
    if status != 200 or not isinstance(body, dict):
        return f"could not compare {branch}...{sha} on {repo} (GitHub returned {status})"
    if body.get("status") not in ("identical", "behind"):
        return f"commit {sha} is not on branch {branch} of {repo} (compare status: {body.get('status')})"
    return None


def _normalize_ip(ip: Any) -> Any:
    if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped is not None:
        return ip.ipv4_mapped
    return ip


def _unsafe_ip_reason(ip: Any, allow_benchmark: bool) -> Optional[str]:
    """Why this address must not be connected to, or None when it is public.

    ``allow_benchmark`` is set only when an HTTP proxy will carry the
    request. The benchmark range is then the proxy's fake DNS answer, not
    the socket we connect to. A literal ``198.18.x.x`` URL stays refused.
    """
    ip = _normalize_ip(ip)
    if isinstance(ip, ipaddress.IPv4Address) and ip in _BENCHMARK_NET:
        if allow_benchmark:
            return None
        return (
            f"{ip} is in 198.18.0.0/15 (benchmark range some proxies return "
            "from DNS); refused unless the request goes through an HTTP proxy"
        )
    if isinstance(ip, ipaddress.IPv4Address) and ip in _CGNAT_NET:
        return f"{ip} is in 100.64.0.0/10 (shared address space); refused"
    if (
        ip.is_private
        or ip.is_loopback
        or ip.is_link_local
        or ip.is_multicast
        or ip.is_reserved
        or ip.is_unspecified
    ):
        return f"private/loopback address ({ip})"
    return None


def _blocked_hostname(host: str) -> Optional[str]:
    name = host.lower().rstrip(".")
    if name in {"localhost", "metadata.google.internal", "metadata.internal"}:
        return f"host {host!r} is not a public address"
    if name.endswith(".localhost") or name.endswith(".local") or name.endswith(".internal"):
        return f"host {host!r} is not a public address"
    return None


def _ip_literal(host: str) -> Optional[Any]:
    try:
        return ipaddress.ip_address(host)
    except ValueError:
        return None


def _request_uses_proxy(host: str) -> bool:
    """True when urllib will send this host to a proxy instead of dialing it."""
    proxies = urllib.request.getproxies()
    if not (proxies.get("https") or proxies.get("http") or proxies.get("all")):
        return False
    return not urllib.request.proxy_bypass(host)


def _prepare_public_fetch(url: str) -> Tuple[Optional[str], Optional[str]]:
    """Check one https URL. Returns ``(error, pin_ip)``.

    ``pin_ip`` is the address to dial. It is None when a proxy carries the
    request (the proxy, not this process, connects to the host).
    """
    parsed = urlparse(url)
    if parsed.scheme != "https":
        return "must use https", None
    if parsed.username or parsed.password:
        return "must not include credentials", None
    host = parsed.hostname
    if not host:
        return "has no host", None
    if parsed.port not in (None, 443):
        return "must use port 443", None
    blocked = _blocked_hostname(host)
    if blocked:
        return blocked, None
    literal = _ip_literal(host)
    uses_proxy = _request_uses_proxy(host)
    # A URL that already is an address is never "DNS returned a benchmark
    # address". Allowing 198.18.0.0/15 here would make the proxy fetch it.
    if literal is not None:
        reason = _unsafe_ip_reason(literal, allow_benchmark=False)
        if reason:
            return f"host {host!r} is {reason}; refused", None
        if uses_proxy:
            return None, None
        return None, str(_normalize_ip(literal))
    try:
        infos = socket.getaddrinfo(host, 443, type=socket.SOCK_STREAM)
    except socket.gaierror as e:
        return f"could not resolve host {host!r}: {e}", None
    pins: List[str] = []
    for info in infos:
        ip = ipaddress.ip_address(info[4][0])
        reason = _unsafe_ip_reason(ip, allow_benchmark=uses_proxy)
        if reason:
            return f"host {host!r} resolves to {reason}; refused", None
        pins.append(str(_normalize_ip(ip)))
    if not pins:
        return f"could not resolve host {host!r}", None
    if uses_proxy:
        return None, None
    return None, pins[0]


class _PinnedHTTPSConnection(http.client.HTTPSConnection):
    """Dial the address we already checked, with TLS verified for the name."""

    def __init__(self, host: str, pin_ip: str, timeout: float):
        super().__init__(
            host, port=443, timeout=timeout, context=ssl.create_default_context()
        )
        self._pin_ip = pin_ip

    def connect(self) -> None:
        sock = socket.create_connection((self._pin_ip, self.port), self.timeout)
        try:
            self.sock = self._context.wrap_socket(sock, server_hostname=self.host)
        except Exception:
            sock.close()
            raise


def _request_target(url: str) -> str:
    parsed = urlparse(url)
    path = parsed.path or "/"
    if parsed.query:
        return f"{path}?{parsed.query}"
    return path


def _pinned_exchange(url: str, method: str, pin_ip: str) -> Tuple[int, Optional[str]]:
    parsed = urlparse(url)
    host = parsed.hostname or ""
    conn = _PinnedHTTPSConnection(host, pin_ip, timeout=10)
    try:
        conn.request(
            method,
            _request_target(url),
            headers={"User-Agent": "agent-gate-cli", "Accept": "*/*"},
        )
        resp = conn.getresponse()
        status = resp.status
        location = resp.getheader("Location")
        resp.close()
        return status, location
    except OSError as e:
        return 0, str(e)
    finally:
        conn.close()


def _proxy_exchange(url: str, method: str) -> Tuple[int, Optional[str]]:
    req = urllib.request.Request(
        url, method=method, headers={"User-Agent": "agent-gate-cli", "Accept": "*/*"}
    )
    try:
        with _opener_no_redirect().open(req, timeout=10) as resp:  # noqa: S310 (checked https)
            return resp.status, None
    except urllib.error.HTTPError as e:
        location = None
        headers = getattr(e, "headers", None)
        if headers is not None:
            location = headers.get("Location")
        if e.code in _REDIRECT_CODES:
            # redirect_request stored the absolute target as the error URL.
            location = getattr(e, "filename", None) or location
        return e.code, location
    except urllib.error.URLError as e:
        return 0, str(e.reason)


def _http_exchange(url: str, method: str, pin_ip: Optional[str]) -> Tuple[int, Optional[str]]:
    """One request, no redirects. ``pin_ip`` None means the proxy dials."""
    if pin_ip:
        return _pinned_exchange(url, method, pin_ip)
    return _proxy_exchange(url, method)


def _verify_github_web_url(url: str) -> Optional[str]:
    """Confirm a github.com evidence link through the API.

    The HTML host is not fetched. On networks whose DNS answers github.com
    with 198.18.0.0/15, a direct fetch is refused by the address check even
    though the API call (a fixed host, no pre-resolved address) still works.
    The token, when set, is sent only to api.github.com.
    """
    parsed = urlparse(url)
    host = (parsed.hostname or "").lower()
    if parsed.scheme != "https" or parsed.username or parsed.password or parsed.port not in (None, 443):
        return f"evidence url {url!r} must be https on port 443 with no credentials"
    if host not in _GITHUB_WEB_HOSTS:
        return f"evidence url {url!r} is not a github.com url"
    raw_path = urllib.parse.unquote(parsed.path or "")
    if any(ch in raw_path for ch in ("\\", "\n", "\r", "\x00")):
        return f"evidence url {url!r} has an unsafe path"
    parts = [p for p in raw_path.split("/") if p]
    if len(parts) < 2:
        return f"evidence url {url!r} has no owner/repo"
    try:
        repo = _quote_repo(f"{parts[0]}/{parts[1]}")
        rest = parts[2:]
        if not rest:
            path = f"/repos/{repo}"
        elif rest[0] in {"commit", "commits"} and len(rest) >= 2:
            path = f"/repos/{repo}/commits/{_quote_sha(rest[1])}"
        elif rest[0] == "pull" and len(rest) >= 2 and rest[1].isdigit() and len(rest[1]) <= 10:
            path = f"/repos/{repo}/pulls/{rest[1]}"
        elif rest[0] in {"blob", "tree"} and len(rest) >= 3:
            ref = _quote_ref(rest[1])
            for segment in rest[2:]:
                if _GITHUB_PART.fullmatch(segment) is None or _dotty(segment):
                    raise ValueError(f"refused path segment {segment!r}")
            file_path = "/".join(urllib.parse.quote(segment, safe="") for segment in rest[2:])
            path = f"/repos/{repo}/contents/{file_path}?ref={urllib.parse.quote(ref, safe='')}"
        else:
            return (
                f"evidence url {url!r} is a GitHub link this check verifies "
                "for a repository, commit, pull request, or blob"
            )
    except ValueError as e:
        return f"evidence url {url!r}: {e}"
    status, _body = _github_get(path)
    if status == 200:
        return None
    return f"evidence url {url!r} was not found via the GitHub API (HTTP {status})"


def _fetch_public_https(url: str) -> Optional[str]:
    current = url
    for hop in range(_MAX_REDIRECTS + 1):
        err, pin = _prepare_public_fetch(current)
        if err:
            label = "evidence url" if hop == 0 else "redirect target"
            return f"{label} {current!r}: {err}"
        redirected_to = None
        last_status = 0
        for method in ("HEAD", "GET"):
            status, location = _http_exchange(current, method, pin)
            last_status = status
            if status in _REDIRECT_CODES and location:
                redirected_to = urljoin(current, location)
                break
            if status == 200:
                return None
            if method == "GET":
                if status == 0:
                    detail = location or "unreachable"
                    return f"evidence url {current!r} unreachable: {detail}"
                return f"evidence url {current!r} returned HTTP {status}"
        if redirected_to is None:
            return f"evidence url {current!r} returned HTTP {last_status}"
        if redirected_to == current:
            return f"evidence url {current!r} redirected to itself"
        if hop == _MAX_REDIRECTS:
            return f"evidence url {url!r} redirected too many times"
        current = redirected_to
    return f"evidence url {url!r} redirected too many times"


def _verify_url_reachable(url: str) -> Optional[str]:
    parsed = urlparse(url)
    if (parsed.hostname or "").lower() in _GITHUB_WEB_HOSTS:
        return _verify_github_web_url(url)
    return _fetch_public_https(url)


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
    event = json.loads(_read_user_text(args.file))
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
    event = json.loads(_read_user_text(args.file))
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
