## 1.2.0

- New action create/validate_ai_output. Checks one LLM step's JSON output against a contract via `POST /egress/{contract_id}`, before it ships. Strips a markdown code fence around the output automatically. A failure does not pass through; the action returns Repair Instructions a follow-up AI step can use to retry. Stop switch and dry run work the same as Validate Record. Payload is null on any failure, regardless of the On Failure disposition picked.

## 1.1.0

Fixes from end-to-end testing on 2026-10-09.

- The connection test and the contract dropdown now fail with a clear message when the Gateway URL does not answer like the DataContractGate API. A web page used to read as "0 contracts" and an empty dropdown.
- Test step in the Zap editor now validates the record against the gateway as a dry run, and shows the real pass or violations. It used to return static sample data without calling DataContractGate.
- Contract accepts a contract name as well as the dropdown's id.
- The dropdown marks contracts that have no stable version. Running against one says to deploy a version, instead of a raw 409.
- The halt message leads with the quarantine id, which Zapier's run view used to truncate away, and no longer promises a replay that free plans cannot do.
- Clearer Record errors and help text for the Code by Zapier step.

## 1.0.0

Initial release.

- New action create/validate_record. Checks one record against a contract. A failure is quarantined and the Zap stops. A pass returns the payload the next step should write.
- New trigger trigger/new_quarantine. Fires when a record is held for failing its contract.
