# DataContractGate GitHub Action

The root composite action (`action.yml`) runs DataContractGate checks in CI. It wraps the same scripts as [`actions/validate`](actions/validate/README.md), [`actions/route-check`](actions/route-check/README.md), and `.github/actions/dbt-contract-check`.

Modes `validate` and `data` run entirely on the runner. They do not call the gateway and do not need an API key. Mode `route-check` is an AISchemaGate repeat-run check and needs an API key secret. Mode `dbt` needs the Rust `contractgate` CLI already installed on the runner.

This file describes how to call the action from a workflow. It does not mean the action is listed on GitHub Marketplace. After a release is published, pin `uses:` to a commit SHA or a release tag.

## Usage

Validate a data file against one contract (local):

```yaml
- uses: nightmoose/contractgate@<ref> # pin to a commit SHA or release tag once published
  with:
    mode: data
    contract: examples/contracts/api/user_events.yaml
    data: examples/contracts/api/pass.json
```

Compile every contract YAML under a directory (local):

```yaml
- uses: nightmoose/contractgate@<ref> # pin to a commit SHA or release tag once published
  with:
    mode: validate
    path: contracts
```

To install the SDK from the action checkout instead of PyPI, set `sdk-source: local`.

## Inputs

| Input | Default | Used by | Meaning |
| --- | --- | --- | --- |
| `mode` | `validate` | all | `validate`, `data`, `route-check`, or `dbt` |
| `path` | `contracts` | validate | Directory of contract YAML files |
| `allow-empty` | `false` | validate | Succeed when the directory has no YAML files |
| `contract` | | data, dbt | Contract YAML file |
| `data` | | data | Data file (JSON object, JSON array, NDJSON, or CSV) |
| `data-format` | `auto` | data | `auto`, `json`, `ndjson`, or `csv` |
| `case` | | route-check | JSON file with `{case, policy}` |
| `traces` | | route-check | Optional traces JSON |
| `api-key` | | route-check | AISchemaGate API key (use a secret) |
| `base-url` | `https://api.datacontractgate.com` | route-check | Gateway URL |
| `schema` | | dbt | dbt `schema.yml` path |
| `model` | | dbt | Model name when the schema has more than one model |
| `binary` | `contractgate` | dbt | Path to the contractgate CLI |
| `python-version` | `3.12` | validate, data, route-check | Python for the check |
| `sdk-source` | `pypi` | validate, data | `pypi` (`pip install contractgate`) or `local` (SDK in the action checkout) |

## Outputs

| Output | Meaning |
| --- | --- |
| `result` | `pass` or `fail` |
| `failed-records` | Failing record count in mode `data` (empty otherwise) |
| `records-checked` | Records checked in mode `data` (empty otherwise) |

## Exit behavior

The action step fails (non-zero) when the check fails.

- `validate`: exit 0 when every contract compiles, 1 when compile fails or no files match (unless `allow-empty` is true).
- `data`: exit 0 when every record passes, 1 when one or more records fail, 2 when the contract or data file cannot be loaded or the file has no records.
- `route-check`: exit 0 on PASS, 1 on FAIL, 2 when the check could not run. Requires `CONTRACTGATE_API_KEY` via the `api-key` input.
- `dbt`: the CLI exit code. Requires the `contractgate` binary (`import dbt <schema> --check-against <contract>`).
- Any other `mode`: exit 2.

See also the narrower actions: [Validate](actions/validate/README.md) and [Route check](actions/route-check/README.md).
