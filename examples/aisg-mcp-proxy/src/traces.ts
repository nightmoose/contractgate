/**
 * Trace file output in the exact `POST /route-check` schema.
 *
 * Reuses `RouteRecorder`, `routeCheck`, and the route-check types from
 * `@nightmoose/aischemagate` unchanged (see
 * `docs/integrations/route-check.md`); this module only adds writing a run
 * of traces to a file so `contractgate route-check --local` (or a live
 * submit, see `submit-route-check.ts`) can read them back.
 *
 * The published `@nightmoose/aischemagate` npm package (0.4.1 at the time
 * this example was written) predates the route-check additions to that
 * SDK, so this imports the built local package the same way
 * `examples/aisg-route-check/demo.mjs` does, instead of the npm-installed
 * one. `cd sdks/aischemagate/typescript && npm install && npm run build`
 * once before running this example's tests or demos. Everything else in
 * this example (`LLMGate`, via `gate.ts`) uses the npm-installed package,
 * since that part is already published.
 */

import { writeFileSync } from 'node:fs';
import {
  RouteRecorder,
  routeCheck,
  type RouteCheckCase,
  type RouteCheckPolicy,
  type RouteCheckTrace,
} from '../../../sdks/aischemagate/typescript/dist/index.js';
// index.js does not re-export these; same package, one level deeper.
import { EXIT_ERROR, EXIT_FAIL, EXIT_PASS } from '../../../sdks/aischemagate/typescript/dist/route-check.js';

export { EXIT_ERROR, EXIT_FAIL, EXIT_PASS, RouteRecorder, routeCheck };
export type { RouteCheckCase, RouteCheckPolicy, RouteCheckTrace };

export function writeTraces(path: string, traces: RouteCheckTrace[]): void {
  writeFileSync(path, `${JSON.stringify(traces, null, 2)}\n`);
}
