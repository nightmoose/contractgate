# DataContractGate on Zapier

Zapier pulls a lead, an order, a row, a form submission out of a system that will never grow a producer. **Validate Record** is the step that checks that object against a contract before the next step writes it.

A failure is quarantined and the Zap stops. A pass continues, and the next step writes the **Payload** DataContractGate returned. Declared PII is already masked.

The integration source is [`zapier/`](../zapier/). The integration has been in Zapier's public directory in Beta since 14 October 2026: <https://zapier.com/apps/datacontractgate/integrations>. Pushing a new version from this directory updates that listing; a not-yet-published version still appears in your own Zap editor the same day.

## 1. Contract and key

1. Sign in at <https://app.datacontractgate.com> and create a key under **Account → API keys**. It starts with `cg_live_`.
2. Deploy a stable contract for the record Zapier pulls. The integration playbook does this from samples: <https://app.datacontractgate.com/llm-integration.md>. A contract with only a draft version cannot validate traffic: the dropdown marks it `draft only: deploy a version first`, and the action says the same if it runs.

The action calls `POST /v1/ingest/{contract_id}` with that key. The contract dropdown and the connection test call `GET /contracts`. `app.datacontractgate.com` forwards any request that carries an `X-Api-Key` header, and anything under `/v1/`, to the gateway.

## 2. Put the action in the Zap editor

From the `zapier` directory of a checkout. If your shell prompt already ends in `zapier`, do not `cd zapier` again.

```bash
npm install
npx zapier-platform login --sso
npx zapier-platform register "DataContractGate"
npx zapier-platform push
```

`npx zapier-platform` is the CLI binary from the `zapier-platform-cli` dev dependency. It is not a separate npm package named `zapier-platform`. `npm install` in this directory is what puts that binary on `npx`.

Log in with a [deploy key](https://developer.zapier.com/partner-settings/deploy-keys/) if the account uses Google, Apple, or SSO (`login --sso`).

`register` writes `zapier/.zapierapprc`. Commit it. The next `push` updates this integration instead of creating another one.

In the Zap editor, search for DataContractGate (public Beta since 14 October 2026). Pushing from this repo still works for a not-yet-published version in your own editor.

Self-hosted gateway: set **Gateway URL** on the connection. Cloud users leave it blank (`https://app.datacontractgate.com`). The connection test fails if that URL does not answer like the DataContractGate API, instead of connecting with zero contracts.

## 3. Build the Zap

1. Trigger: the app Zapier is pulling from (Salesforce, a form, a sheet, Shopify, whatever has the record).
2. Most triggers hand you separate fields, not one JSON object. Add **Code by Zapier** → Run Javascript:

```javascript
output = [{ record: JSON.stringify(inputData) }];
```

3. **DataContractGate → Validate Record**
   - Contract: pick the one you deployed. A mapped or typed contract name also works; it is looked up on the key.
   - Record: map `record` from the Code step.
   - Leave **Stop the Zap when the record fails** on.
   - Leave **Dry run** off once you have seen one pass and one fail. Dry run writes nothing.
   - Idempotency Key: map a stable source id (lead id, order id) so a Zap retry does not quarantine the same record twice inside 24 hours.
   - **Test step** in the editor validates the record for real as a dry run: it shows pass or the violations, and writes no quarantine row and no usage.
4. Next step: the write (sheet, warehouse, the next app). Map fields from **Payload**, not from the original trigger.

Turn **Stop the Zap when the record fails** off only when a Path or Filter should handle the reject. Filter on **Passed** is true. Payload is null when the record failed, so a later step cannot write the bad object by mapping Payload.

**New Quarantined Record** polls `GET /quarantine` (newest 100) if something else needs to hear about rejects — a Slack message, a ticket — including rejects that did not come from this Zap. Its **Record** field is empty unless event bodies are stored.

## What a reject does

DataContractGate writes a quarantine row with the violations. The halt message leads with its id (`Quarantined as <id>.`) because Zapier's run view truncates long messages. The Zap task is halted, not failed, so a string of bad records will not turn the Zap off. Zapier will not retry a halted task.

The record body is stored, and so replayable, only on a paid plan with event payload storage on ([reference](event-payload-storage-reference.md)). Otherwise the row still shows what failed and why; fix the source record or the contract and let the next run through. With a stored body, replay from the Quarantine tab or `POST /quarantine/replay`.

A dry-run reject halts (when the stop switch is on) and quarantines nothing.

## What you can map

| Field | On a pass | On a fail, stop switch off |
|---|---|---|
| Passed | true | false |
| Payload | The record the next step should write | null |
| Violations | empty | One line per violation: `field: message` |
| Quarantine ID | empty | The quarantine row, unless this was a dry run |
| Contract Version | The version that ran | The version that ran |

## Validate AI Output

**Validate AI Output** checks one LLM step's JSON output against a contract before it ships. It calls `POST /egress/{contract_id}` — the egress side of the same gateway Validate Record uses for ingestion.

Put it after an AI step (ChatGPT, Claude, or similar) and before the step that writes the output. Map the AI step's text output into **AI Output**. A markdown code fence around it (```` ```json ... ``` ````) is stripped automatically.

If the AI step's output isn't one JSON object — it's not valid JSON, it's an array, or it's some other bare value — Validate AI Output treats that as a failure on its own, without calling the gateway.

Inputs:

- **Contract** — the contract this output has to satisfy, listed from the API key.
- **AI Output** — the AI step's raw text output.
- **Contract Version** — leave blank to use the latest stable version.
- **On failure** — `block`, `fail`, or `tag`. Default `fail`, which is right for one AI output: a failing output must not ship. Block and Tag matter for multi-record batches; here Payload is still null on any failure regardless of which you pick.
- **Stop the Zap when the output fails** — on by default. Turn it off only if a later Path or Filter should handle the failure, or a follow-up AI step should retry using Repair Instructions.
- **Dry run** — off by default. On checks the output without writing an audit row, a quarantine row, or usage.

Outputs: Passed, Contract Version, Violation Count, Violations, Repair Instructions, Payload (null on failure), AI Output (parsed), Disposition, Dry Run, Quarantined Count.

To retry a failing output: turn **Stop the Zap when the output fails** off, map **Repair Instructions** into a follow-up AI step, then check again with a Path or Filter on **Passed**.
