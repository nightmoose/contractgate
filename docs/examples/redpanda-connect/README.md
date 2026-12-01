# DataContractGate + Redpanda Connect

Validate every JSON message with DataContractGate before it lands on a clean topic.
Uses the built-in `http` processor with the `redpanda` input and output (`seed_brokers`). No custom Go plugin.

## Pipeline

```
topic raw  →  POST /v1/ingest/{id}  →  topic clean       (failed == 0)
                                  ↘  topic quarantine  (else)
```

HTTP 422 is a **rejected event**, not an outage. The recipe lists it in
`successful_on` so Redpanda Connect parses the body and routes instead of retrying.

## Run

```bash
export CONTRACTGATE_API_KEY=cg_live_...
export CONTRACTGATE_CONTRACT_ID=11111111-1111-1111-1111-111111111111
export REDPANDA_BROKERS=localhost:9092

rpk connect run docs/examples/redpanda-connect/contractgate.yaml
```

Smoke test without a Redpanda broker:

```bash
rpk connect run docs/examples/redpanda-connect/generate.yaml
```

The smoke-test events match `contracts/examples/user_events.yaml`. Deploy that
contract and set `CONTRACTGATE_CONTRACT_ID` to its id before running the test.

Hosted API: `https://api.datacontractgate.com`. Self-hosted: set `CONTRACTGATE_URL`.

## Works alongside Schema Registry

This recipe complements Redpanda Schema Registry. It does not replace it.
Schema Registry ID validation only checks that the schema ID on a record is
registered. It does not check that the payload matches your data contract.
DataContractGate fills that gap by validating every record's content against
the contract before it reaches the clean topic.

## Links

- DataContractGate: https://www.datacontractgate.com
- Redpanda Connect secrets: https://docs.redpanda.com/connect/configuration/secrets/
- Redpanda community: https://github.com/redpanda-data/community/discussions

## Community blurb (Redpanda GitHub Discussions)

> DataContractGate is a semantic contract gateway in front of your topics.
> Drop this Redpanda Connect YAML in: every JSON record is POSTed to
> `/v1/ingest/{id}`; pass goes to `events.clean`, fail goes to
> `events.quarantine`. It complements Schema Registry: SR checks that the
> schema ID is registered, DataContractGate checks that the payload matches the contract.
> Recipe: https://github.com/nightmoose/contractgate/tree/main/docs/examples/redpanda-connect
> More: https://www.datacontractgate.com
