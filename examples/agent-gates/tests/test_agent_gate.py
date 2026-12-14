import json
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


def test_load_contract_does_not_fetch_when_contract_dir_given(monkeypatch, tmp_path):
    def fail_fetch(relative_path):
        raise AssertionError("should not fetch when --contract points at a real (if incomplete) dir")

    monkeypatch.setattr(agent_gate, "_fetch_raw", fail_fetch)
    with pytest.raises(FileNotFoundError):
        agent_gate.load_contract("agent_status", tmp_path / "empty")
