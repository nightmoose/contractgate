/**
 * Contract search UI (RFC-122 phase 5) with mocked gateway routes.
 */

import { test, expect, Route } from "@playwright/test";

const CONTRACT_ID = "aaaaaaaa-0000-0000-0000-000000000001";
const RELATED_ID = "bbbbbbbb-0000-0000-0000-000000000002";

const CONTRACTS = [
  {
    id: CONTRACT_ID,
    name: "user_events",
    multi_stable_resolution: "strict",
    latest_stable_version: "1.0.0",
    version_count: 1,
  },
];

const CONTRACT_DETAIL = {
  id: CONTRACT_ID,
  name: "user_events",
  description: null,
  multi_stable_resolution: "strict",
  created_at: "2026-04-01T00:00:00Z",
  updated_at: "2026-04-01T00:00:00Z",
  version_count: 1,
  latest_stable_version: "1.0.0",
};

const VERSIONS = [
  {
    version: "1.0.0",
    state: "stable",
    created_at: "2026-04-01T00:00:00Z",
    promoted_at: "2026-04-02T00:00:00Z",
    deprecated_at: null,
  },
];

const VERSION_STABLE = {
  id: "v-stable-id",
  contract_id: CONTRACT_ID,
  version: "1.0.0",
  state: "stable",
  yaml_content:
    'version: "1.0"\nname: user_events\nontology:\n  entities:\n    - name: user_id\n      type: string\n      required: true\nglossary: []\nmetrics: []',
  created_at: "2026-04-01T00:00:00Z",
  promoted_at: "2026-04-02T00:00:00Z",
  deprecated_at: null,
  compliance_mode: false,
};

const RELATED_DETAIL = {
  id: RELATED_ID,
  name: "user_signup",
  description: null,
  multi_stable_resolution: "strict",
  created_at: "2026-04-01T00:00:00Z",
  updated_at: "2026-04-01T00:00:00Z",
  version_count: 1,
  latest_stable_version: "1.0.0",
};

const RELATED_VERSION_STABLE = {
  ...VERSION_STABLE,
  id: "v-related-stable-id",
  contract_id: RELATED_ID,
};

async function mockApiRoutes(page: import("@playwright/test").Page) {
  const API = process.env.NEXT_PUBLIC_API_URL ?? "http://localhost:3001";

  await page.route(`${API}/contracts`, (route: Route) => {
    if (route.request().method() === "GET") {
      route.fulfill({ json: CONTRACTS });
    } else {
      route.fulfill({ json: CONTRACT_DETAIL });
    }
  });

  await page.route(`${API}/contracts/${CONTRACT_ID}`, (route: Route) => {
    route.fulfill({ json: CONTRACT_DETAIL });
  });

  await page.route(`${API}/contracts/${CONTRACT_ID}/versions`, (route: Route) => {
    route.fulfill({ json: VERSIONS });
  });

  await page.route(`${API}/contracts/${CONTRACT_ID}/versions/1.0.0`, (route: Route) => {
    route.fulfill({ json: VERSION_STABLE });
  });

  await page.route(`${API}/contracts/${CONTRACT_ID}/name-history`, (route: Route) => {
    route.fulfill({
      json: [
        {
          id: "nh-1",
          contract_id: CONTRACT_ID,
          old_name: "user_events_old",
          new_name: "user_events",
          changed_at: "2026-04-01T00:00:00Z",
        },
      ],
    });
  });

  await page.route(`${API}/contracts/${RELATED_ID}`, (route: Route) => {
    route.fulfill({ json: RELATED_DETAIL });
  });

  await page.route(`${API}/contracts/${RELATED_ID}/versions`, (route: Route) => {
    route.fulfill({ json: VERSIONS });
  });

  await page.route(`${API}/contracts/${RELATED_ID}/versions/1.0.0`, (route: Route) => {
    route.fulfill({ json: RELATED_VERSION_STABLE });
  });

  await page.route(`${API}/contracts/${RELATED_ID}/name-history`, (route: Route) => {
    route.fulfill({ json: [] });
  });

  await page.route(`${API}/contracts/search/related*`, (route: Route) => {
    route.fulfill({
      json: {
        contract_id: CONTRACT_ID,
        results: [
          {
            contract_id: RELATED_ID,
            name: "user_signup",
            latest_stable_version: "1.0.0",
            similarity: 0.92,
          },
        ],
      },
    });
  });

  await page.route(`${API}/contracts/search/duplicates*`, (route: Route) => {
    route.fulfill({
      json: {
        contract_id: CONTRACT_ID,
        likely_duplicates: [],
        likely_conflicts: [],
      },
    });
  });

  await page.route(`${API}/stats`, (route: Route) => {
    route.fulfill({
      json: {
        total_events: 0,
        passed_events: 0,
        failed_events: 0,
        pass_rate: 0,
        avg_validation_us: 0,
        p50_validation_us: 0,
        p95_validation_us: 0,
        p99_validation_us: 0,
      },
    });
  });
}

test("Related tab lists similar contracts", async ({ page }) => {
  await mockApiRoutes(page);
  await page.goto("/contracts");
  await page.waitForLoadState("networkidle");
  await page.getByRole("button", { name: /edit \/ view/i }).first().click();
  await page.getByRole("button", { name: /^Related$/i }).click();
  await expect(page.getByText("user_signup")).toBeVisible();
  await expect(page.getByText("92%")).toBeVisible();
});

test("Switching contract via Related tab does not leak the previous contract's name history", async ({
  page,
}) => {
  await mockApiRoutes(page);
  await page.goto("/contracts");
  await page.waitForLoadState("networkidle");
  await page.getByRole("button", { name: /edit \/ view/i }).first().click();

  // Load contract A's (user_events) name history first, so stale state is
  // on the modal before we switch contracts underneath it.
  await page.getByRole("button", { name: /^Versions\b/i }).click();
  await expect(page.getByText("user_events_old")).toBeVisible();

  // Switch to the related contract (user_signup) without closing the modal.
  await page.getByRole("button", { name: /^Related$/i }).click();
  await page.getByRole("button", { name: "user_signup" }).click();

  // The new contract has no name history; the old contract's entry must
  // not still be showing for it.
  await page.getByRole("button", { name: /^Versions\b/i }).click();
  await expect(page.getByText("user_events_old")).not.toBeVisible();
  await expect(page.getByText(/has always been named.*user_signup/)).toBeVisible();
});