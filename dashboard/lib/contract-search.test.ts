import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  capabilityFromStatus,
  suggestShowsNeighbors,
  type SuggestResponse,
} from "./contract-search";
import { csvRowsToSamples } from "./contract-search-samples";

describe("capabilityFromStatus", () => {
  it("maps global disable 404 to disabled", () => {
    const r = capabilityFromStatus(
      404,
      { error: "contract search is not enabled on this deployment" },
      (b) => b,
    );
    assert.equal(r.status, "disabled");
  });

  it("maps not indexed 404", () => {
    const r = capabilityFromStatus(
      404,
      { error: "contract abc is not indexed for search; call POST" },
      (b) => b,
    );
    assert.equal(r.status, "not_indexed");
  });

  it("maps plan_limit 402", () => {
    const body = {
      error: "plan_limit",
      code: "plan_limit",
      resource: "contract_search",
      message: "upgrade",
    };
    const r = capabilityFromStatus(402, body, (b) => b);
    assert.equal(r.status, "plan_limit");
    if (r.status === "plan_limit") assert.equal(r.message, "upgrade");
  });

  it("still maps legacy plan_limit 403", () => {
    const body = {
      error: "plan_limit",
      code: "plan_limit",
      resource: "contract_search",
      message: "upgrade",
    };
    const r = capabilityFromStatus(403, body, (b) => b);
    assert.equal(r.status, "plan_limit");
  });
});

describe("suggestShowsNeighbors", () => {
  const base: SuggestResponse = {
    field_count: 1,
    sample_count: 1,
    yaml_sketch: "name: x",
    nearest: [
      {
        contract_id: "a",
        name: "b",
        similarity: 0.9,
        overlapping_fields: [],
      },
    ],
  };

  it("shows when close_match is missing", () => {
    assert.equal(suggestShowsNeighbors(base), true);
  });

  it("hides when close_match is false", () => {
    assert.equal(suggestShowsNeighbors({ ...base, close_match: false }), false);
  });
});

describe("csvRowsToSamples", () => {
  it("parses header and rows", () => {
    const rows = csvRowsToSamples("id,name\n1,Alice\n2,Bob");
    assert.deepEqual(rows, [
      { id: "1", name: "Alice" },
      { id: "2", name: "Bob" },
    ]);
  });
});