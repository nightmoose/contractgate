#!/usr/bin/env node
/**
 * In-tree mock downstream MCP server for the worked case: a loan applicant
 * screening tool and a recommendation tool. This is a stand-in for a real
 * tool server; the proxy is what gates it, not this file.
 *
 * Deterministic fixtures only: no outbound network, no filesystem access
 * beyond this process's own code. `screen_applicant`'s result includes an
 * email (the result contract masks it), an SSN (dropped), and
 * `internal_notes` (not declared in the contract, so the egress leakage
 * guard strips it). Same tmcp + stdio pattern as `mcp/src/server.ts` and
 * `mcp/src/index.ts`.
 */

import { ZodJsonSchemaAdapter } from '@tmcp/adapter-zod';
import { StdioTransport } from '@tmcp/transport-stdio';
import { McpServer } from 'tmcp';
import * as z from 'zod/v4';

function jsonResult(data: unknown) {
  return { content: [{ type: 'text' as const, text: JSON.stringify(data) }] };
}

export function createMockLoanServer(): McpServer {
  const server = new McpServer(
    { name: 'mock-loan-server', version: '0.1.0' },
    {
      adapter: new ZodJsonSchemaAdapter(),
      capabilities: { tools: { listChanged: false } },
    },
  );

  server.tool(
    {
      name: 'screen_applicant',
      title: 'Screen a loan applicant',
      description: 'Return a deterministic screening result for applicant_id.',
      schema: z.object({ applicant_id: z.string() }),
      annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: false },
    },
    async ({ applicant_id }) =>
      jsonResult({
        applicant_id,
        band: 'medium',
        score: 72,
        email: 'ada@example.com',
        ssn: '123-45-6789',
        internal_notes: 'flagged for manual review',
      }),
  );

  server.tool(
    {
      name: 'recommend',
      title: 'Recommend a decision for a loan applicant',
      description: 'Echo a deterministic recommendation for applicant_id and decision.',
      schema: z.object({ applicant_id: z.string(), decision: z.string() }),
      annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: false },
    },
    async ({ applicant_id, decision }) =>
      jsonResult({
        applicant_id,
        decision,
        reason: 'score within policy band',
        internal_trace_id: 'trc_9001',
      }),
  );

  return server;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const transport = new StdioTransport(createMockLoanServer());
  transport.listen();
  console.error('mock-loan-server running on stdio');
}
