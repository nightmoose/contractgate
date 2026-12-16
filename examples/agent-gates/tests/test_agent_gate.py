import ipaddress
import json
import socket
import sys
from pathlib import Path

import pytest

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(ROOT))

import agent_gate  # noqa: E402

EXAMPLES = ROOT / "examples"
NOW_ET = "2026-12-14T12:00:00-05:00"


def run(args):
    return agent_gate.main(args)


# ---------------------------------------------------------------------------
# One passing / one failing sample per contract
# ---------------------------------------------------------------------------


def test_agent_status_pass():
    assert run(["status", str(EXAMPLES / "agent_status.pass.json"), "--now", NOW_ET]) == 0


def test_agent_status_fail():
    assert run(["status", str(EXAMPLES / "agent_status.fail.json"), "--now", NOW_ET]) == 1


def test_done_claim_pass():
    assert run(["done", str(EXAMPLES / "done_claim.pass.json")]) == 0


def test_done_claim_fail():
    assert run(["done", str(EXAMPLES / "done_claim.fail.json")]) == 1


def test_agent_action_pass():
    assert run(["action", str(EXAMPLES / "agent_action.pass.json")]) == 0


def test_agent_action_fail():
    assert run(["action", str(EXAMPLES / "agent_action.fail.json")]) == 1


# ---------------------------------------------------------------------------
# Markdown STATE.md parsing: takes the LAST block
# ---------------------------------------------------------------------------


def test_markdown_takes_last_status_block():
    text = (EXAMPLES / "state.sample.md").read_text()
    status = agent_gate.parse_markdown_status(text)
    assert status["agent"] == "claude-code"
    assert status["end_state"] == "DONE"
    assert status["date_et"] == "2026-12-14T11:50:00-05:00"
    assert status["waiting_on"] == "none"
    assert status["open_items"] == [
        {"text": "Wire the CLI into the nightly agent loop", "owner": "platform-team"},
        {"text": "Add a Rust-side catalog test once the contracts stabilize", "owner": "claude-code"},
    ]


def test_markdown_file_passes_the_gate():
    assert run(["status", str(EXAMPLES / "state.sample.md"), "--now", NOW_ET]) == 0


def test_heading_carries_the_date_and_end_state():
    # The last block is the one real status files use: the clock and the
    # result live in the heading, and the body is `- ` lines.
    text = """Agent: claude-code

## Kickoff (2026-12-10, 9:00 AM ET)

End state: DONE
Summary: older block that must not win
Open items:
- stale item (owner: someone)

## END STATE (2026-12-14, 12:50 PM ET): UNFINISHED (dashboard page still needs a browser check)
- Fix status headings that carry the date (owner: platform-team)
- Keep the URL check off private addresses (owner: platform-team)
"""
    status = agent_gate.parse_markdown_status(text)
    assert status["agent"] == "claude-code"
    assert status["end_state"] == "UNFINISHED"
    assert status["date_et"] == "2026-12-14T12:50:00-05:00"
    assert status["summary"] == "dashboard page still needs a browser check"
    assert status["open_items"] == [
        {"text": "Fix status headings that carry the date", "owner": "platform-team"},
        {"text": "Keep the URL check off private addresses", "owner": "platform-team"},
    ]


def test_heading_status_file_passes_the_gate(tmp_path):
    text = """Agent: claude-code

## END STATE (2026-12-14, 12:50 PM ET): UNFINISHED (dashboard page still needs a browser check)
- Fix status headings that carry the date (owner: platform-team)
"""
    path = tmp_path / "STATE.md"
    path.write_text(text)
    assert run(["status", str(path), "--now", "2026-12-14T13:00:00-05:00"]) == 0


# ---------------------------------------------------------------------------
# Staleness
# ---------------------------------------------------------------------------


def test_staleness_default_24h_rejects_old_report():
    far_future = "2026-12-20T12:00:00-05:00"  # 6 days after the pass sample's date_et
    assert run(["status", str(EXAMPLES / "agent_status.pass.json"), "--now", far_future]) == 1


def test_staleness_max_age_hours_flag_can_tighten_the_window():
    # date_et is 2026-12-14T11:30:00-05:00; 2.5h later is well inside the
    # contract's fixed 24h freshness rule, but --max-age-hours can still
    # fail it on a tighter, CLI-only threshold.
    a_bit_later = "2026-12-14T14:00:00-05:00"
    assert run([
        "status", str(EXAMPLES / "agent_status.pass.json"),
        "--now", a_bit_later, "--max-age-hours", "1",
    ]) == 1


# ---------------------------------------------------------------------------
# X weighted length
# ---------------------------------------------------------------------------


def test_x_weighted_length_counts_urls_as_23():
    text = "a" * 10 + " https://example.com/a-very-long-path-well-past-23-chars"
    assert agent_gate.x_weighted_length(text) == 10 + 1 + 23  # 10 a's, 1 space, 1 weighted url


def test_x_weighted_length_plain_text_is_real_length():
    assert agent_gate.x_weighted_length("hello world") == len("hello world")


# ---------------------------------------------------------------------------
# Network verification (mocked) — `done --verify`
# ---------------------------------------------------------------------------


@pytest.fixture
def verified_claim(tmp_path):
    claim = json.loads((EXAMPLES / "done_claim.pass.json").read_text())
    path = tmp_path / "claim.json"
    path.write_text(json.dumps(claim))
    return path


def test_done_verify_passes_when_evidence_checks_out(monkeypatch, verified_claim):
    monkeypatch.setattr(agent_gate, "_verify_commit_exists", lambda repo, sha: None)
    monkeypatch.setattr(agent_gate, "_verify_branch_contains", lambda repo, branch, sha: None)
    monkeypatch.setattr(agent_gate, "_verify_url_reachable", lambda url: None)
    assert run(["done", str(verified_claim), "--verify"]) == 0


def test_done_verify_fails_when_commit_is_not_found(monkeypatch, verified_claim):
    monkeypatch.setattr(
        agent_gate, "_verify_commit_exists", lambda repo, sha: f"commit {sha} not found on {repo} (GitHub returned 404)"
    )
    monkeypatch.setattr(agent_gate, "_verify_branch_contains", lambda repo, branch, sha: None)
    monkeypatch.setattr(agent_gate, "_verify_url_reachable", lambda url: None)
    assert run(["done", str(verified_claim), "--verify"]) == 1


def test_done_verify_fails_when_tests_passed_lt_tests_total(monkeypatch, tmp_path):
    claim = json.loads((EXAMPLES / "done_claim.pass.json").read_text())
    claim["evidence"]["tests_passed"] = 11  # schema-valid (<=), but not == tests_total
    path = tmp_path / "claim.json"
    path.write_text(json.dumps(claim))
    monkeypatch.setattr(agent_gate, "_verify_commit_exists", lambda repo, sha: None)
    monkeypatch.setattr(agent_gate, "_verify_branch_contains", lambda repo, branch, sha: None)
    monkeypatch.setattr(agent_gate, "_verify_url_reachable", lambda url: None)
    assert run(["done", str(path), "--verify"]) == 1


# ---------------------------------------------------------------------------
# Exit codes
# ---------------------------------------------------------------------------


def test_missing_file_is_a_usage_error():
    assert run(["status", str(EXAMPLES / "does-not-exist.json")]) == 2


# ---------------------------------------------------------------------------
# The curl-one-liner fallback: fetch a missing contract/policy from GitHub
# raw, but only when the caller didn't pass --contract/--policy and there
# is nothing on disk next to the script.
# ---------------------------------------------------------------------------


def test_load_contract_fetches_when_missing_and_no_override(monkeypatch, tmp_path):
    monkeypatch.setattr(agent_gate, "DEFAULT_CONTRACT_DIR", tmp_path / "nowhere")
    real_yaml = (ROOT / "contracts" / "agent_status.yaml").read_text()
    calls = []

    def fake_fetch(relative_path):
        calls.append(relative_path)
        return real_yaml

    monkeypatch.setattr(agent_gate, "_fetch_raw", fake_fetch)
    compiled = agent_gate.load_contract("agent_status", None)
    assert calls == ["contracts/agent_status.yaml"]
    assert compiled.contract.name == "agent_status"


def test_oversized_input_is_a_usage_error(tmp_path):
    path = tmp_path / "big.json"
    path.write_bytes(b"{" + b"a" * (agent_gate.MAX_INPUT_BYTES + 1))
    assert run(["status", str(path)]) == 2


# ---------------------------------------------------------------------------
# URL verification: GitHub goes through the API, and 198.18.0.0/15 is
# allowed only when a proxy carries the request.
# ---------------------------------------------------------------------------


_COMMIT_URL = (
    "https://github.com/nightmoose/contractgate/commit/"
    "58384e8dcad85d541ead2122c110db0c082c0844"
)


def test_github_url_is_checked_via_the_api_not_dns(monkeypatch):
    def explode(*_args, **_kwargs):
        raise AssertionError("github.com must not be resolved or fetched")

    monkeypatch.setattr(agent_gate.socket, "getaddrinfo", explode)
    monkeypatch.setattr(agent_gate, "_http_exchange", explode)

    def fake_get(path):
        assert path == (
            "/repos/nightmoose/contractgate/commits/"
            "58384e8dcad85d541ead2122c110db0c082c0844"
        )
        return 200, {}

    monkeypatch.setattr(agent_gate, "_github_get", fake_get)
    assert agent_gate._verify_url_reachable(_COMMIT_URL) is None


def test_github_url_rejects_dotdot_without_a_request(monkeypatch):
    def explode(path):
        raise AssertionError(path)

    monkeypatch.setattr(agent_gate, "_github_get", explode)
    err = agent_gate._verify_url_reachable("https://github.com/nightmoose/../commit/aaaaaaaa")
    assert err
    assert agent_gate._verify_commit_exists("foo/..", "abc1234")
    assert agent_gate._verify_branch_contains("acme/app", "../secret", "abc1234")


def test_benchmark_range_is_refused_unless_a_proxy_carries_the_request(monkeypatch):
    def fake_dns(host, *_args, **_kwargs):
        assert host == "example.com"
        return [(socket.AF_INET, socket.SOCK_STREAM, 6, "", ("198.18.1.5", 443))]

    monkeypatch.setattr(agent_gate.socket, "getaddrinfo", fake_dns)
    calls = []

    def exchange(url, method, pin):
        calls.append((url, method, pin))
        return 200, None

    monkeypatch.setattr(agent_gate, "_http_exchange", exchange)

    monkeypatch.setattr(agent_gate, "_request_uses_proxy", lambda host: False)
    refused = agent_gate._verify_url_reachable("https://example.com/evidence")
    assert refused and "198.18" in refused
    assert calls == []

    monkeypatch.setattr(agent_gate, "_request_uses_proxy", lambda host: True)
    assert agent_gate._verify_url_reachable("https://example.com/evidence") is None
    assert calls and calls[0][2] is None  # proxy dials; we do not connect to 198.18


def test_mapped_loopback_and_cgnat_are_refused():
    mapped = ipaddress.ip_address("::ffff:127.0.0.1")
    assert agent_gate._unsafe_ip_reason(mapped, allow_benchmark=False)
    cgnat = ipaddress.ip_address("100.64.0.1")
    assert agent_gate._unsafe_ip_reason(cgnat, allow_benchmark=True)


def test_literal_benchmark_address_stays_refused_with_a_proxy(monkeypatch):
    monkeypatch.setattr(agent_gate, "_request_uses_proxy", lambda host: True)
    monkeypatch.setattr(
        agent_gate, "_http_exchange", lambda *_a, **_k: (_ for _ in ()).throw(AssertionError("fetched"))
    )
    err = agent_gate._verify_url_reachable("https://198.18.0.5/secret")
    assert err and "198.18" in err
    loopback = agent_gate._verify_url_reachable("https://127.0.0.1/")
    assert loopback and "127.0.0.1" in loopback


def test_redirect_to_a_loopback_address_is_not_fetched(monkeypatch):
    calls = []

    def prepare(url):
        host = agent_gate.urlparse(url).hostname
        if host == "127.0.0.1":
            return "host '127.0.0.1' is private/loopback address (127.0.0.1); refused", None
        if host == "example.com":
            return None, "93.184.216.34"
        return f"unexpected host {host}", None

    def exchange(url, method, pin):
        calls.append(url)
        host = agent_gate.urlparse(url).hostname
        if host == "example.com" and method == "HEAD":
            return 302, "https://127.0.0.1/latest"
        return 200, None

    monkeypatch.setattr(agent_gate, "_prepare_public_fetch", prepare)
    monkeypatch.setattr(agent_gate, "_http_exchange", exchange)
    err = agent_gate._verify_url_reachable("https://example.com/evidence")
    assert err and "127.0.0.1" in err
    assert calls == ["https://example.com/evidence"]


def test_load_contract_does_not_fetch_when_contract_dir_given(monkeypatch, tmp_path):
    def fail_fetch(relative_path):
        raise AssertionError("should not fetch when --contract points at a real (if incomplete) dir")

    monkeypatch.setattr(agent_gate, "_fetch_raw", fail_fetch)
    with pytest.raises(FileNotFoundError):
        agent_gate.load_contract("agent_status", tmp_path / "empty")
