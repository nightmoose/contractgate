# Contract packs

A contract pack is a ready-made DataContractGate contract plus two synthetic samples: one that passes and one that fails. Check a pack with one CLI command.

| Pack | Domain |
| --- | --- |
| [stripe-charges](stripe-charges/README.md) | Exported Stripe charge objects (core fields). |
| [stripe-customers](stripe-customers/README.md) | Exported Stripe customer objects (core fields). |
| [shopify-orders](shopify-orders/README.md) | Shopify orders CSV export (core columns). |
| [hubspot-contacts](hubspot-contacts/README.md) | HubSpot CRM contact properties (defaults). |
| [appraisal-review-events](appraisal-review-events/README.md) | Lifecycle events for residential mortgage appraisal review orders. |
| [healthcare-prior-auth](healthcare-prior-auth/README.md) | Structured records from healthcare prior-authorization decision letters. |

The four vendor packs (`stripe-charges`, `stripe-customers`, `shopify-orders`, `hubspot-contacts`) are built from the public catalog seeds in `catalog/seeds/`. They are not affiliated with those vendors. All sample data in every pack is synthetic.

## Prerequisites

Install the DataContractGate CLI:

```bash
cargo install --git https://github.com/nightmoose/contractgate contractgate --bin contractgate
```

From a checkout you can also build it with `cargo build --release --bin contractgate` and put `target/release` on `PATH`.

## Check a pack

From the repository root, replace `<name>` with a pack directory:

```bash
contractgate test --contract examples/packs/<name>/contract.yaml --data examples/packs/<name>/pass.json
```

Exit code 0: every record passes.

```bash
contractgate test --contract examples/packs/<name>/contract.yaml --data examples/packs/<name>/fail.json
```

Exit code 1: one or more records fail validation. Exit code 2 means the contract or the data file could not be loaded.
