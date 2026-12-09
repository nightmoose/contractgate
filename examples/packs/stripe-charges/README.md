# stripe-charges

Contract for an exported Stripe charge: `id`, `object`, `amount`, `amount_captured`, `amount_refunded`, `currency`, `customer`, `description`, `paid`, `refunded`, `captured`, `status`, `created`, `livemode`, `receipt_email`, `payment_intent`.

Built from the public catalog seed `catalog/seeds/stripe-charges/contract.yaml`. Compatible with Stripe's Charge object shape. Not affiliated with Stripe. Sample data is synthetic.

Files: `contract.yaml`, `pass.json` (passes), `fail.json` (three broken records).

## Check it

From the repository root:

```bash
contractgate test --contract examples/packs/stripe-charges/contract.yaml --data examples/packs/stripe-charges/pass.json
```

Exit code 0.

```bash
contractgate test --contract examples/packs/stripe-charges/contract.yaml --data examples/packs/stripe-charges/fail.json
```

Exit code 1.

From this folder:

```bash
contractgate test --contract contract.yaml --data pass.json
contractgate test --contract contract.yaml --data fail.json
```

## Expected failing output

```
  record    0  amount               missing_required_field Required field 'amount' is missing
  record    1  paid                 type_mismatch        Field 'paid' expected type Boolean, got string
  record    2  currency             missing_required_field Required field 'currency' is missing

contract: stripe-charges
data:     examples/packs/stripe-charges/fail.json  (3 records)

  PASS  0
  FAIL  3

3/3 records failed (100.0%)
```

Record 0 renames `amount` to `amount_cents`. The CLI reports the original required field as missing. Record 1 puts a string in `paid` (boolean). Record 2 omits required `currency`.

Renamed or extra columns are flagged as `undeclared_field` only when the contract sets `compliance_mode: true`. This contract does not, so `amount_cents` is not reported on its own.
