# appraisal-review-events

Lifecycle events for residential mortgage appraisal review orders: `order_id`, `customer`, `state`, `loan_type`, `event_type`, `ts`, `minutes`. The contract sets `compliance_mode: true` and `null_as_absent: true`. `minutes` is required when `event_type` is `review_completed`.

This is a generic data-domain pack built from a synthetic proof. Sample data is synthetic only.

Files: `contract.yaml`, `pass.json` (passes), `fail.json` (three broken records).

## Check it

From the repository root:

```bash
contractgate test --contract examples/packs/appraisal-review-events/contract.yaml --data examples/packs/appraisal-review-events/pass.json
```

Exit code 0.

```bash
contractgate test --contract examples/packs/appraisal-review-events/contract.yaml --data examples/packs/appraisal-review-events/fail.json
```

Exit code 1.

From this folder:

```bash
contractgate test --contract contract.yaml --data pass.json
contractgate test --contract contract.yaml --data fail.json
```

## Expected failing output

```
  record    0  minutes              cross_field_violation Cross-field rule 'minutes required if event_type == "review_completed"' failed: 'minutes' is missing
  record    0  review_minutes       undeclared_field     Field 'review_minutes' is not declared in the contract ontology. Compliance mode rejects undeclared fields.
  record    1  minutes              type_mismatch        Field 'minutes' expected type Integer, got string
  record    2  order_id             missing_required_field Required field 'order_id' is missing

contract: appraisal-review-events
data:     examples/packs/appraisal-review-events/fail.json  (3 records)

  PASS  0
  FAIL  3

3/3 records failed (100.0%)
```

Record 0 renames `minutes` to `review_minutes` on a `review_completed` event. The CLI reports the original field as missing (the cross-field rule) and, because `compliance_mode` is true, also reports `undeclared_field` for `review_minutes`. Record 1 puts a string in `minutes` (integer). Record 2 omits required `order_id`.

Renamed or extra columns are flagged as `undeclared_field` only when the contract sets `compliance_mode: true`.
