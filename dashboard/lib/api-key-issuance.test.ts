import assert from "node:assert/strict";
import test from "node:test";
import { generateUniqueApiKey, isSameOrigin, wantsReplace } from "./api-key-issuance";

const KEY_RE = /^cg_live_[0-9a-f]{48}$/;

test("generateUniqueApiKey returns a well-formed key on the first try", async () => {
  const { rawKey, keyPrefix, keyHash } = await generateUniqueApiKey(async () => false);
  assert.match(rawKey, KEY_RE);
  assert.equal(keyPrefix, rawKey.slice(0, 12));
  assert.equal(keyPrefix.length, 12);
  // base64 SHA-256 digest, standard alphabet with padding: 44 chars.
  assert.equal(keyHash.length, 44);
});

test("generateUniqueApiKey regenerates on a prefix collision", async () => {
  const seenPrefixes: string[] = [];
  let calls = 0;
  const { keyPrefix } = await generateUniqueApiKey(async (prefix) => {
    calls += 1;
    seenPrefixes.push(prefix);
    // Collide on the first attempt only, so the second generation must win.
    return calls === 1;
  });
  assert.equal(calls, 2);
  assert.equal(seenPrefixes.length, 2);
  assert.equal(keyPrefix, seenPrefixes[1]);
  assert.notEqual(seenPrefixes[0], seenPrefixes[1]);
});

test("generateUniqueApiKey gives up after maxAttempts rather than looping forever", async () => {
  let calls = 0;
  await generateUniqueApiKey(async () => {
    calls += 1;
    return true; // always "collides"
  }, 3);
  assert.equal(calls, 2); // loop runs attempts 1..maxAttempts-1, then returns the last candidate
});

test("isSameOrigin accepts a matching Origin header", () => {
  const req = new Request("https://app.datacontractgate.com/api/keys", {
    method: "POST",
    headers: { Host: "app.datacontractgate.com", Origin: "https://app.datacontractgate.com" },
  });
  assert.equal(isSameOrigin(req), true);
});

test("isSameOrigin rejects a cross-origin Origin header", () => {
  const req = new Request("https://app.datacontractgate.com/api/keys", {
    method: "POST",
    headers: { Host: "app.datacontractgate.com", Origin: "https://evil.example.com" },
  });
  assert.equal(isSameOrigin(req), false);
});

test("isSameOrigin rejects a request with neither Origin nor Referer", () => {
  const req = new Request("https://app.datacontractgate.com/api/keys", {
    method: "POST",
    headers: { Host: "app.datacontractgate.com" },
  });
  assert.equal(isSameOrigin(req), false);
});

test("wantsReplace is true only for { replace: true }", () => {
  assert.equal(wantsReplace({ replace: true }), true);
  assert.equal(wantsReplace({ replace: false }), false);
  assert.equal(wantsReplace({}), false);
});

test("wantsReplace handles a literal JSON null body without throwing", () => {
  assert.equal(wantsReplace(null), false);
});

test("wantsReplace handles non-object JSON bodies without throwing", () => {
  assert.equal(wantsReplace("replace"), false);
  assert.equal(wantsReplace(42), false);
  assert.equal(wantsReplace(true), false);
});
