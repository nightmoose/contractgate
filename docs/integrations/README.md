# Integration guides

Copy-paste guides for the two products that share this gateway:

- **DataContractGate** validates events on the way in (`POST /v1/ingest/{contract_id}`), quarantines failures, and replays them after a fix. Recipes: [`examples/recipes/`](../../examples/recipes/).
- **AISchemaGate** validates structured model output on the way out (`POST /egress/{contract_id}`), including `min`, `max`, `pattern`, `enum`, and `compliance_mode`.

| Guide | What it wires |
|---|---|
| [Vercel AI SDK](vercel-ai-sdk.md) | `LanguageModelV4Middleware` / `wrapGenerate`, structured output, bounded auto-repair |
| [OpenAI, Anthropic, Pydantic, Instructor](openai-anthropic-structured-output.md) | Semantic value drift that JSON Schema accepts |
| [Gate an agent's tools](gate-agent-tools.md) | Start here for agents: arguments and results against a contract, `synth --invalid` negative tests, HTTP, SDKs, MCP, and what the gate is not |
| [MCP proxy](mcp-proxy.md) | Put the tool gate at the protocol layer: a local proxy in front of other MCP servers so the model cannot skip the check |
| [Repeat-run route check](route-check.md) | Rerun a case N times and fail the release if any run skipped a required tool or broke step ordering |
| [LangGraph tool-call gate](langgraph-tool-gate.md) | `compliance_mode: true` on tool arguments and state transitions |
| [LangChain, LlamaIndex, Instructor](python-framework-adapters.md) | Python output parsers and a before-Pydantic Instructor hook |

The API host for every example is `https://api.datacontractgate.com`. Keys are `cg_live_...` from the dashboard.
