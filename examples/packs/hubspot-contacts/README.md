# hubspot-contacts

Contract for HubSpot CRM contact properties: `id`, `email`, `firstname`, `lastname`, `phone`, `company`, `lifecyclestage`, `hs_object_id`, `createdate`, `lastmodifieddate`.

Built from the public catalog seed `catalog/seeds/hubspot-contacts/contract.yaml`. Compatible with HubSpot's documented default contact properties. Not affiliated with HubSpot. Sample data is synthetic.

Files: `contract.yaml`, `pass.json` (passes), `fail.json` (three broken records).

## Check it

From the repository root:

```bash
contractgate test --contract examples/packs/hubspot-contacts/contract.yaml --data examples/packs/hubspot-contacts/pass.json
```

Exit code 0.

```bash
contractgate test --contract examples/packs/hubspot-contacts/contract.yaml --data examples/packs/hubspot-contacts/fail.json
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
  record    1  id                   type_mismatch        Field 'id' expected type String, got integer
  record    2  id                   missing_required_field Required field 'id' is missing

contract: hubspot-contacts
data:     examples/packs/hubspot-contacts/fail.json  (3 records)

  PASS  0
  FAIL  3

3/3 records failed (100.0%)
```

Record 0 renames `id` to `contact_id`. The CLI reports the original required field as missing. Record 1 puts an integer in `id` (string). Record 2 omits required `id`.

Renamed or extra columns are flagged as `undeclared_field` only when the contract sets `compliance_mode: true`. This contract does not, so `contact_id` is not reported on its own.
