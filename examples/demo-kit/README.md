# DataContractGate demo kit

A five-minute tour: one contract, three CSV files, and the results you
should see. Data is a slice of public NYC yellow taxi trips (January 2019).

| File | What it is |
|---|---|
| `contract.yaml` | 8-field trip contract with types, enums, ranges and a date pattern. `compliance_mode: true` rejects columns the contract doesn't list. |
| `clean.csv` | 20 trips. All pass. |
| `drift.csv` | 10 trips. `passenger_count` was renamed to `passengers` and `tip_amount` was added. All fail. |
| `bad_values.csv` | 12 trips. 10 have one or two bad values, 2 are fine. |
| `to_json.py` | Turns a CSV into the JSON array the ingest API takes (numbers become numbers, empty cells are dropped). |
| `expected_results.md` | Counts and top violations for each file, checked against the live API. |

## Run it

You need a free account at https://app.datacontractgate.com/auth/signup and an
API key from the Account page (API keys section). Python 3 and `curl` are
the only other tools.

```bash
export KEY=cg_live_...            # your API key
B=https://api.datacontractgate.com
```

1. Create the contract and promote it to stable:

```bash
ID=$(python3 -c 'import json;print(json.dumps({"name":"taxi_trips_demo","yaml_content":open("contract.yaml").read()}))' |
  curl -s $B/contracts -H "x-api-key: $KEY" -H 'Content-Type: application/json' -d @- |
  python3 -c 'import json,sys;print(json.load(sys.stdin)["id"])')
echo $ID
curl -s -X POST $B/contracts/$ID/versions/1.0.0/promote -H "x-api-key: $KEY" > /dev/null
```

2. Validate each file. `dry_run=true` checks without storing anything or
   counting toward your monthly events:

```bash
for f in clean drift bad_values; do
  python3 to_json.py $f.csv |
    curl -s "$B/v1/ingest/$ID?dry_run=true" -H "x-api-key: $KEY" \
      -H 'Content-Type: application/json' -d @- |
    python3 -c 'import json,sys;d=json.load(sys.stdin);print(sys.argv[1],"passed",d["passed"],"failed",d["failed"])' $f
done
```

3. See why rows failed:

```bash
python3 to_json.py bad_values.csv |
  curl -s "$B/v1/ingest/$ID?dry_run=true" -H "x-api-key: $KEY" \
    -H 'Content-Type: application/json' -d @- |
  python3 -c 'import json,sys;[print(r["index"],v["message"]) for r in json.load(sys.stdin)["results"] for v in r["violations"]]'
```

4. Drop `?dry_run=true` to store failures in quarantine, then list them or
   download the failures as CSV:

```bash
curl -s "$B/quarantine?contract_id=$ID&limit=100" -H "x-api-key: $KEY"
curl -s "$B/contracts/$ID/quarantine/export?format=csv" -H "x-api-key: $KEY"
curl -s "$B/contracts/$ID/report" -H "x-api-key: $KEY"
```

## Notes

- The ingest API takes JSON (`application/json` array) or NDJSON
  (`application/x-ndjson`), up to 10 MB per request. It does not take CSV,
  which is why `to_json.py` is here.
- HTTP status tells you the batch outcome: `200` all passed, `207` some
  failed, `422` all failed. The body has `passed`, `failed` and per-row
  `results[].violations`.
- On Cloud Free, quarantine keeps the failure and the reason but not the
  record body, so replay is a Pro feature. Fix the data and send it again.
- Without `compliance_mode: true`, extra columns pass through silently and
  only the renamed column would be caught.
