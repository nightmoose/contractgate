#!/usr/bin/env python3
"""Turn a CSV into the JSON array DataContractGate's ingest API expects.

Numbers become JSON numbers, empty cells are left out, everything else stays
a string. Usage: python3 to_json.py clean.csv > clean.json
"""
import csv, json, sys


def cell(v):
    for cast in (int, float):
        try:
            return cast(v)
        except ValueError:
            pass
    return v


rows = [{k: cell(v) for k, v in r.items() if v != ""} for r in csv.DictReader(open(sys.argv[1]))]
json.dump(rows, sys.stdout)
