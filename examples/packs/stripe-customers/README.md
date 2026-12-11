# stripe-customers

Contract for an exported Stripe customer: `id`, `object`, `email`, `name`, `description`, `phone`, `created`, `currency`, `balance`, `delinquent`, `livemode`.

Built from the public catalog seed `catalog/seeds/stripe-customers/contract.yaml`. Compatible with Stripe's Customer object shape. Not affiliated with Stripe. Sample data is synthetic.

Files: `contract.yaml`, `pass.json` (passes), `fail.json` (three broken records).

## Check it

From the repository root:

```bash
contractgate test --contract examples/packs/stripe-customers/contract.yaml --data examples/packs/stripe-customers/pass.json
```

Exit code 0.

```bash
contractgate test --contract examples/packs/stripe-customers/contract.yaml --data examples/packs/stripe-customers/fail.json
```

Exit code 1.

From this folder:

```bash
contractgate test --contract contract.yaml --data pass.json
contractgate test --contract contract.yaml --data fail.json
```

## Expected failing output

```
  record    0  id                   missing_required_field Required field 'id' is missing
  record    1  created              type_mismatch        Field 'created' expected type Integer, got string
  record    2  object               missing_required_field Required field 'object' is missing

contract: stripe-customers
data:     examples/packs/stripe-customers/fail.json  (3 records)

  PASS  0
  FAIL  3

3/3 records failed (100.0%)
```

Record 0 renames `id` to `customer_id`. The CLI reports the original required field as missing. Record 1 puts a string in `created` (integer). Record 2 omits required `object`.

Renamed or extra columns are flagged as `undeclared_field` only when the contract sets `compliance_mode: true`. This contract does not, so `customer_id` is not reported on its own.
