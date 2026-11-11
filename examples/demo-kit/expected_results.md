# Expected results

Checked against `https://api.datacontractgate.com` on 2026-11-11 with
`contract.yaml` (version 1.0.0, promoted), using `to_json.py` and
`POST /v1/ingest/{id}`. Dry run and stored runs gave the same counts.

| File | Rows | Passed | Failed | HTTP |
|---|---|---|---|---|
| `clean.csv` | 20 | 20 | 0 | 200 |
| `drift.csv` | 10 | 0 | 10 | 422 |
| `bad_values.csv` | 12 | 2 | 10 | 207 |

## drift.csv

Every row has the same three violations:

| Field | Kind | Rows |
|---|---|---|
| `passenger_count` | `missing_required_field` | 10 |
| `passengers` | `undeclared_field` | 10 |
| `tip_amount` | `undeclared_field` | 10 |

## bad_values.csv

| Row (0-based) | Message |
|---|---|
| 0 | Field 'vendor_id' value 7 not in allowed set: [1, 2] |
| 1 | Field 'passenger_count' value 0 is below minimum 1 |
| 2 | Field 'passenger_count' expected type Integer, got string |
| 3 | Field 'trip_distance' value -3.2 is below minimum 0 |
| 4 | Field 'payment_type' value "bitcoin" not in allowed set: ["card", "cash", "no_charge", "dispute"] |
| 5 | Field 'fare_amount' value 4500 exceeds maximum 1000 |
| 6 | Field 'pickup_at' value "01/01/2019 00:30" does not match required pattern |
| 7 | Required field 'total_amount' is missing |
| 8 | Field 'payment_type' value "Card" not in allowed set: ["card", "cash", "no_charge", "dispute"] |
| 9 | Field 'passenger_count' value 9 exceeds maximum 6; Field 'fare_amount' value -12.5 is below minimum 0 |
| 10, 11 | pass |

Top violations: `passenger_count` range (2), `payment_type` enum (2),
`fare_amount` range (2), then one each of `vendor_id` enum,
`passenger_count` type, `trip_distance` range, `pickup_at` pattern and
`total_amount` missing.
