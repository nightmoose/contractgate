import assert from "node:assert/strict";
import test, { mock } from "node:test";

type Row = {
  id: number;
  user_id: string;
  event: string;
  provider: string | null;
  created_at: string;
};

const state: {
  rows: Row[];
  users: Record<string, string | null>;
  released: number[][];
  claimCalls: number;
} = {
  rows: [],
  users: {},
  released: [],
  claimCalls: 0,
};

mock.module("@supabase/supabase-js", {
  exports: {
    createClient: () => ({
      rpc: async () => {
        state.claimCalls += 1;
        return { data: state.rows, error: null };
      },
      from: () => ({
        update: () => ({
          in: async (_column: string, ids: number[]) => {
            state.released.push(ids);
            return { error: null };
          },
        }),
      }),
      auth: {
        admin: {
          getUserById: async (id: string) => {
            const email = state.users[id];
            if (!email) return { data: { user: null }, error: null };
            return { data: { user: { email } }, error: null };
          },
        },
      },
    }),
  },
});

process.env.NEXT_PUBLIC_SUPABASE_URL = "https://example.supabase.co";
process.env.SUPABASE_SERVICE_ROLE_KEY = "test-service-role";

const { GET, POST } = await import("./route");

const originalFetch = globalThis.fetch;

function resetEnv() {
  process.env.AUTH_ALERT_TO = "owner@example.com";
  process.env.RESEND_API_KEY = "re_test_key";
  delete process.env.AUTH_ALERT_FROM;
}

test.beforeEach(() => {
  state.rows = [];
  state.users = {};
  state.released = [];
  state.claimCalls = 0;
  resetEnv();
  globalThis.fetch = originalFetch;
});

test.after(() => {
  globalThis.fetch = originalFetch;
});

test("POST with no pending rows returns sent 0 and does not email", async () => {
  let called = false;
  globalThis.fetch = async () => {
    called = true;
    return new Response("{}", { status: 200 });
  };
  const res = await POST();
  assert.equal(res.status, 200);
  assert.deepEqual(await res.json(), { sent: 0 });
  assert.equal(called, false);
  assert.equal(state.released.length, 0);
});

test("POST sends one signup to the owner address", async () => {
  state.rows = [
    {
      id: 1,
      user_id: "11111111-1111-1111-1111-111111111111",
      event: "signup",
      provider: "email",
      created_at: "2026-12-08T15:00:00.000Z",
    },
  ];
  state.users["11111111-1111-1111-1111-111111111111"] = "ada@example.com";
  let body: { from?: string; to?: string[]; subject?: string; html?: string } = {};
  globalThis.fetch = async (input, init) => {
    assert.equal(String(input), "https://api.resend.com/emails");
    body = JSON.parse(String(init?.body));
    const headers = new Headers(init?.headers);
    assert.equal(headers.get("Authorization"), "Bearer re_test_key");
    return new Response("{}", { status: 200 });
  };
  const res = await POST();
  assert.equal(res.status, 200);
  assert.deepEqual(await res.json(), { sent: 1 });
  assert.deepEqual(body.to, ["owner@example.com"]);
  assert.equal(body.subject, "DataContractGate: 1 signup, 0 sign-ins");
  assert.match(body.html ?? "", /ada@example.com/);
  assert.match(body.html ?? "", /2026-12-08 15:00:00 UTC/);
  assert.match(body.html ?? "", /2026-12-08 10:00:00 EST/);
  assert.equal(body.from, "DataContractGate Alerts <alerts@nightmoose.com>");
  assert.equal(state.released.length, 0);
});

test("POST batches mixed events into one email", async () => {
  state.rows = [
    {
      id: 2,
      user_id: "22222222-2222-2222-2222-222222222222",
      event: "signup",
      provider: "github",
      created_at: "2026-12-08T16:00:00.000Z",
    },
    {
      id: 3,
      user_id: "33333333-3333-3333-3333-333333333333",
      event: "signin",
      provider: "email",
      created_at: "2026-12-08T16:05:00.000Z",
    },
    {
      id: 4,
      user_id: "44444444-4444-4444-4444-444444444444",
      event: "signin",
      provider: "github",
      created_at: "2026-12-08T16:06:00.000Z",
    },
  ];
  state.users["22222222-2222-2222-2222-222222222222"] = "a@example.com";
  state.users["33333333-3333-3333-3333-333333333333"] = "b@example.com";
  state.users["44444444-4444-4444-4444-444444444444"] = null;
  let body: { subject?: string; html?: string } = {};
  globalThis.fetch = async (_input, init) => {
    body = JSON.parse(String(init?.body));
    return new Response("{}", { status: 200 });
  };
  const res = await POST();
  assert.equal(res.status, 200);
  assert.deepEqual(await res.json(), { sent: 3 });
  assert.equal(body.subject, "DataContractGate: 1 signup, 2 sign-ins");
  assert.match(body.html ?? "", /deleted user/);
});

test("POST releases the claim when alert env is unset", async () => {
  delete process.env.AUTH_ALERT_TO;
  state.rows = [
    {
      id: 9,
      user_id: "99999999-9999-9999-9999-999999999999",
      event: "signup",
      provider: "email",
      created_at: "2026-12-08T15:00:00.000Z",
    },
  ];
  let called = false;
  globalThis.fetch = async () => {
    called = true;
    return new Response("{}", { status: 200 });
  };
  const res = await POST();
  assert.equal(res.status, 503);
  assert.equal(called, false);
  assert.deepEqual(state.released, [[9]]);
});

test("POST releases the claim when Resend fails", async () => {
  state.rows = [
    {
      id: 11,
      user_id: "11111111-1111-1111-1111-111111111111",
      event: "signin",
      provider: "email",
      created_at: "2026-12-08T15:00:00.000Z",
    },
  ];
  state.users["11111111-1111-1111-1111-111111111111"] = "ada@example.com";
  globalThis.fetch = async () => new Response("nope", { status: 500 });
  const res = await POST();
  assert.equal(res.status, 502);
  assert.deepEqual(state.released, [[11]]);
});

test("POST HTML-escapes user-derived values", async () => {
  state.rows = [
    {
      id: 12,
      user_id: "12121212-1212-1212-1212-121212121212",
      event: "signup",
      provider: `git<script>&"hub`,
      created_at: "2026-12-08T15:00:00.000Z",
    },
  ];
  state.users["12121212-1212-1212-1212-121212121212"] = `a<b>&"c'@example.com`;
  let html = "";
  globalThis.fetch = async (_input, init) => {
    html = JSON.parse(String(init?.body)).html;
    return new Response("{}", { status: 200 });
  };
  const res = await POST();
  assert.equal(res.status, 200);
  assert.doesNotMatch(html, /<script>/);
  assert.match(html, /git&lt;script&gt;&amp;&quot;hub/);
  assert.match(html, /a&lt;b&gt;&amp;&quot;c&#39;@example.com/);
});

test("GET returns 405", async () => {
  const res = await GET();
  assert.equal(res.status, 405);
});
