"""Validate data records against one DataContractGate contract. Local, no network.

Uses the installed ``contractgate`` SDK (``Contract.from_yaml`` + ``compile`` +
``validate``). Exit 0 when every record passes, 1 when any record fails, 2 on
usage or load errors.
"""

from __future__ import annotations

import argparse
import csv
import io
import json
import sys
from pathlib import Path
from typing import Any, List, Optional, Sequence

from contractgate.contract import Contract, FieldDefinition, FieldType
from contractgate.exceptions import ContractCompileError

EXIT_OK = 0
EXIT_FAIL = 1
EXIT_ERROR = 2


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="contractgate-check-data",
        description="Validate records in a data file against one contract YAML (local, no network).",
    )
    parser.add_argument("--contract", required=True, help="Contract YAML file.")
    parser.add_argument("--data", required=True, help="Data file to validate.")
    parser.add_argument(
        "--format",
        dest="data_format",
        default="auto",
        choices=("auto", "json", "ndjson", "csv"),
        help="auto: .csv is CSV, otherwise a JSON object, JSON array, or NDJSON.",
    )
    args = parser.parse_args(list(argv) if argv is not None else None)

    contract_path = Path(args.contract)
    data_path = Path(args.data)
    try:
        compiled = _load_contract(contract_path)
        raw = data_path.read_text(encoding="utf-8")
    except ContractCompileError as e:
        print(f"FAIL  {e}", file=sys.stderr)
        return EXIT_ERROR
    except OSError as e:
        print(f"FAIL  {e}", file=sys.stderr)
        return EXIT_ERROR

    fmt = _resolve_format(data_path.name, args.data_format)
    try:
        if fmt == "csv":
            records = _parse_csv(raw, compiled.contract.entities)
        elif fmt == "ndjson":
            records = _parse_ndjson(raw)
        elif fmt == "json":
            records = _parse_json_only(raw)
        else:
            records = _parse_json_or_ndjson(raw)
    except ValueError as e:
        print(f"FAIL  {e}", file=sys.stderr)
        return EXIT_ERROR

    if not records:
        print("FAIL  no records in data file", file=sys.stderr)
        return EXIT_ERROR

    passed = 0
    for index, record in enumerate(records, start=1):
        if isinstance(record, str):
            print(f"FAIL  record {index}: -: {record}")
            continue
        if not isinstance(record, dict):
            print(f"FAIL  record {index}: -: record must be a JSON object")
            continue
        result = compiled.validate(record)
        if result.passed:
            passed += 1
            continue
        for violation in result.violations:
            print(f"FAIL  record {index}: {violation.field}: {violation.message}")

    total = len(records)
    print(f"{passed}/{total} records passed")
    return EXIT_OK if passed == total else EXIT_FAIL


def _load_contract(path: Path):
    text = path.read_text(encoding="utf-8")
    return Contract.from_yaml(text).compile()


def _resolve_format(filename: str, explicit: str) -> str:
    if explicit != "auto":
        return explicit
    if filename.lower().endswith(".csv"):
        return "csv"
    return "auto"


def _parse_json_only(raw: str) -> List[Any]:
    trimmed = raw.strip()
    if not trimmed:
        return []
    try:
        value = json.loads(trimmed)
    except json.JSONDecodeError as e:
        raise ValueError(f"data is not valid JSON: {e}") from e
    return _records_from_json_value(value)


def _parse_json_or_ndjson(raw: str) -> List[Any]:
    trimmed = raw.lstrip()
    if not trimmed.strip():
        return []
    try:
        value = json.loads(trimmed)
    except json.JSONDecodeError:
        return _parse_ndjson(raw)
    return _records_from_json_value(value)


def _records_from_json_value(value: Any) -> List[Any]:
    if isinstance(value, list):
        return list(value)
    if isinstance(value, dict):
        return [value]
    raise ValueError("data must be a JSON object, array, or NDJSON")


def _parse_ndjson(raw: str) -> List[Any]:
    records: List[Any] = []
    for line in raw.splitlines():
        if not line.strip():
            continue
        try:
            records.append(json.loads(line))
        except json.JSONDecodeError as e:
            snippet = line if len(line) <= 80 else line[:80]
            records.append(f"JSON parse error: {e} (input: {snippet})")
    return records


def _parse_csv(raw: str, fields: Sequence[FieldDefinition]) -> List[Any]:
    reader = csv.reader(io.StringIO(raw))
    try:
        headers = next(reader)
    except StopIteration:
        return []
    header_types = [_field_type_for_path(fields, name) for name in headers]
    records: List[Any] = []
    for row in reader:
        if not row or all(cell == "" for cell in row):
            continue
        obj: dict[str, Any] = {}
        for i, cell in enumerate(row):
            if cell == "":
                continue
            key = headers[i] if i < len(headers) else f"col_{i}"
            ty = header_types[i] if i < len(header_types) else None
            obj[key] = _csv_cell_value(cell, ty)
        records.append(obj)
    return records


def _field_type_for_path(fields: Sequence[FieldDefinition], path: str) -> Optional[FieldType]:
    for field in fields:
        if field.name == path:
            return field.field_type
    for field in fields:
        if len(path) <= len(field.name) or not path.startswith(field.name):
            continue
        rest = path[len(field.name) :]
        if rest.startswith("."):
            props = field.properties or []
            found = _field_type_for_path(props, rest[1:])
            if found is not None:
                return found
        elif rest.startswith("["):
            item = field.items
            if item is None:
                continue
            while rest.startswith("["):
                end = rest.find("]")
                if end < 0:
                    break
                rest = rest[end + 1 :]
            if rest.startswith("."):
                rest = rest[1:]
            if rest == "":
                return item.field_type
            props = item.properties or []
            found = _field_type_for_path(props, rest)
            if found is not None:
                return found
    return None


def _csv_cell_value(cell: str, field_type: Optional[FieldType]) -> Any:
    if field_type == FieldType.INTEGER:
        try:
            return int(cell)
        except ValueError:
            return cell
    if field_type == FieldType.FLOAT:
        try:
            number = float(cell)
        except ValueError:
            return cell
        if number != number:  # NaN
            return cell
        return number
    if field_type == FieldType.BOOLEAN:
        lowered = cell.lower()
        if lowered == "true":
            return True
        if lowered == "false":
            return False
        return cell
    return cell


if __name__ == "__main__":
    raise SystemExit(main())
