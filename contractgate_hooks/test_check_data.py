"""Tests for contractgate_hooks/check_data.py."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = Path(__file__).resolve().parent / "check_data.py"
CONTRACT = ROOT / "examples/contracts/api/user_events.yaml"
PASS_JSON = ROOT / "examples/contracts/api/pass.json"
FAIL_JSON = ROOT / "examples/contracts/api/fail.json"
BAD_CONTRACT = ROOT / "tests/fixtures/cli/invalid_missing_name.yaml"


def _run(*args: str, input_text: str | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        input=input_text,
        text=True,
        capture_output=True,
        check=False,
    )


def test_pass_json_exits_zero() -> None:
    result = _run("--contract", str(CONTRACT), "--data", str(PASS_JSON))
    assert result.returncode == 0, result.stderr
    assert "1/1 records passed" in result.stdout


def test_fail_json_exits_one() -> None:
    result = _run("--contract", str(CONTRACT), "--data", str(FAIL_JSON))
    assert result.returncode == 1
    assert "event_type" in result.stdout
    assert "amount" in result.stdout
    assert "0/1 records passed" in result.stdout


def test_ndjson_mixed(tmp_path: Path) -> None:
    data = tmp_path / "events.ndjson"
    data.write_text(
        '{"user_id":"u_1","event_type":"click","timestamp":1}\n'
        "not-json\n"
        '{"user_id":"u_2","event_type":"delete","timestamp":2}\n',
        encoding="utf-8",
    )
    result = _run("--contract", str(CONTRACT), "--data", str(data), "--format", "ndjson")
    assert result.returncode == 1
    assert "FAIL  record 2:" in result.stdout
    assert "FAIL  record 3:" in result.stdout
    assert "1/3 records passed" in result.stdout


def test_csv_pass_and_fail(tmp_path: Path) -> None:
    good = tmp_path / "good.csv"
    good.write_text(
        "user_id,event_type,timestamp,amount\n"
        "u_123,purchase,1714000000,49.99\n",
        encoding="utf-8",
    )
    ok = _run("--contract", str(CONTRACT), "--data", str(good), "--format", "auto")
    assert ok.returncode == 0, ok.stdout + ok.stderr
    assert "1/1 records passed" in ok.stdout

    bad = tmp_path / "bad.csv"
    bad.write_text(
        "user_id,event_type,timestamp,amount\n"
        "u_123,delete,1714000000,-5\n",
        encoding="utf-8",
    )
    failed = _run("--contract", str(CONTRACT), "--data", str(bad))
    assert failed.returncode == 1
    assert "0/1 records passed" in failed.stdout


def test_bad_contract_exits_two() -> None:
    result = _run("--contract", str(BAD_CONTRACT), "--data", str(PASS_JSON))
    assert result.returncode == 2
    assert "FAIL" in result.stderr


def test_missing_data_exits_two(tmp_path: Path) -> None:
    result = _run("--contract", str(CONTRACT), "--data", str(tmp_path / "nope.json"))
    assert result.returncode == 2


if __name__ == "__main__":
    raise SystemExit(pytest.main([__file__, "-q"]))
