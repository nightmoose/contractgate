import assert from "node:assert/strict";
import test from "node:test";

// DEMO_MODE is captured at module load (lib/demo.ts), so it's fixed for this
// whole file. It is checked *after* the CSRF guard and the
// AUTO_SIGNUP_KEY_ENABLED kill switch in the route, so both of those can
// still be exercised here without needing a real Supabase session —
// anything past the demo-mode check needs a request-scoped Next.js
// `cookies()` store, which a plain node:test run doesn't provide, and is
// covered by the staging browser run in the RFC's test plan instead.
process.env.NEXT_PUBLIC_DEMO_MODE = "1";
const { POST } = await import("./route");

function postRequest(body: unknown, headers: Record<string, string> = {}): Request {
  return new Request("http://localhost/api/keys/bootstrap", {
    method: "POST",
    headers: { Host: "localhost", "Content-Type": "application/json", ...headers },
    body: JSON.stringify(body),
  });
}

test("rejects a cross-origin request before touching any session or the DB", async () => {
  const res = await POST(postRequest({}, { Origin: "https://evil.example.com" }));
  assert.equal(res.status, 403);
  assert.equal(res.headers.get("Cache-Control"), "no-store");
  const body = (await res.json()) as { issued: boolean; reason: string };
  assert.equal(body.issued, false);
  assert.equal(body.reason, "forbidden");
});

test("rejects a same-origin request with no Origin/Referer at all", async () => {
  const res = await POST(postRequest({}));
  assert.equal(res.status, 403);
});

test("AUTO_SIGNUP_KEY_ENABLED=false short-circuits before the demo-mode check", async () => {
  process.env.AUTO_SIGNUP_KEY_ENABLED = "false";
  try {
    const res = await POST(postRequest({}, { Origin: "http://localhost" }));
    assert.equal(res.status, 200);
    const body = (await res.json()) as { issued: boolean; reason: string };
    assert.equal(body.issued, false);
    assert.equal(body.reason, "feature_disabled");
  } finally {
    delete process.env.AUTO_SIGNUP_KEY_ENABLED;
  }
});

test("demo mode never issues a key (no real org, no real session)", async () => {
  const res = await POST(postRequest({}, { Origin: "http://localhost" }));
  assert.equal(res.status, 200);
  const body = (await res.json()) as { issued: boolean; reason: string };
  assert.equal(body.issued, false);
  assert.equal(body.reason, "demo_mode");
});
