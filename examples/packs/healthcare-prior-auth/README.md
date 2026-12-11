# healthcare-prior-auth

Structured records extracted from healthcare prior-authorization decision letters: `patient_id`, `payer`, `auth_number`, `service_code`, `units`, `start_date`, `end_date`, `status`. The contract sets `compliance_mode: true`. `end_date` must be on or after `start_date`.

This is a generic data-domain pack built from a synthetic proof. Sample data is synthetic only.

Files: `contract.yaml`, `pass.json` (passes), `fail.json` (three broken records).

## Check it

From the repository root:

```bash
contractgate test --contract examples/packs/healthcare-prior-auth/contract.yaml --data examples/packs/healthcare-prior-auth/pass.json
```

Exit code 0.

```bash
contractgate test --contract examples/packs/healthcare-prior-auth/contract.yaml --data examples/packs/healthcare-prior-auth/fail.json
```

Exit code 1.

From this folder:

```bash
contractgate test --contract contract.yaml --data pass.json
contractgate test --contract contract.yaml --data fail.json
```

## Expected failing output

```
  record    0  auth_number          missing_required_field Required field 'auth_number' is missing
  record    0  authorization_number undeclared_field     Field 'authorization_number' is not declared in the contract ontology. Compliance mode rejects undeclared fields.
  record    1  units                type_mismatch        Field 'units' expected type Integer, got string
  record    2  status               missing_required_field Required field 'status' is missing

contract: healthcare-prior-auth
data:     examples/packs/healthcare-prior-auth/fail.json  (3 records)

  PASS  0
  FAIL  3

3/3 records failed (100.0%)
```

Record 0 renames `auth_number` to `authorization_number`. The CLI reports the original required field as missing and, because `compliance_mode` is true, also reports `undeclared_field` for the new name. Record 1 puts a string in `units` (integer). Record 2 omits required `status`.

Renamed or extra columns are flagged as `undeclared_field` only when the contract sets `compliance_mode: true`.
