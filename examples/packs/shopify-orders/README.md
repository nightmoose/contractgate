# shopify-orders

Contract for a Shopify orders CSV export: `Name`, `Email`, `Financial Status`, `Fulfillment Status`, `Currency`, `Subtotal`, `Shipping`, `Taxes`, `Total`, `Created at`. Money columns are decimal strings.

Built from the public catalog seed `catalog/seeds/shopify-orders/contract.yaml`. Compatible with Shopify's documented orders CSV. Not affiliated with Shopify. Sample data is synthetic.

Files: `contract.yaml`, `pass.json` (passes), `fail.json` (three broken records).

## Check it

From the repository root:

```bash
contractgate test --contract examples/packs/shopify-orders/contract.yaml --data examples/packs/shopify-orders/pass.json
```

Exit code 0.

```bash
contractgate test --contract examples/packs/shopify-orders/contract.yaml --data examples/packs/shopify-orders/fail.json
```

Exit code 1.

From this folder:

```bash
contractgate test --contract contract.yaml --data pass.json
contractgate test --contract contract.yaml --data fail.json
```

## Expected failing output

```
  record    0  Total                missing_required_field Required field 'Total' is missing
  record    1  Total                type_mismatch        Field 'Total' expected type String, got float
  record    2  Name                 missing_required_field Required field 'Name' is missing

contract: shopify-orders
data:     examples/packs/shopify-orders/fail.json  (3 records)

  PASS  0
  FAIL  3

3/3 records failed (100.0%)
```

Record 0 renames `Total` to `Order Total`. The CLI reports the original required field as missing. Record 1 puts a number in `Total` (string). Record 2 omits required `Name`.

Renamed or extra columns are flagged as `undeclared_field` only when the contract sets `compliance_mode: true`. This contract does not, so `Order Total` is not reported on its own.
