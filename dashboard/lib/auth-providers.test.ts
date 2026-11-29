import assert from "node:assert/strict";
import test from "node:test";
import { isAuthProviderEnabled, parseAuthProviders } from "./auth-providers";

test("defaults to github-only when unset or empty", () => {
  assert.deepEqual(parseAuthProviders(undefined), ["github"]);
  assert.deepEqual(parseAuthProviders(null), ["github"]);
  assert.deepEqual(parseAuthProviders(""), ["github"]);
  assert.deepEqual(parseAuthProviders("   "), ["github"]);
});

test("parses a comma-separated list, trimming and lowercasing", () => {
  assert.deepEqual(parseAuthProviders("github,google"), ["github", "google"]);
  assert.deepEqual(parseAuthProviders(" GitHub , Google , Azure "), ["github", "google", "azure"]);
  assert.deepEqual(parseAuthProviders("gitlab"), ["gitlab"]);
});

test("ignores unknown tokens", () => {
  assert.deepEqual(parseAuthProviders("github,bitbucket,google"), ["github", "google"]);
  assert.deepEqual(parseAuthProviders("not-a-provider"), ["github"]);
});

test("drops duplicate tokens", () => {
  assert.deepEqual(parseAuthProviders("github,github,google,google"), ["github", "google"]);
});

test("isAuthProviderEnabled checks membership in the parsed list", () => {
  assert.equal(isAuthProviderEnabled("github", undefined), true);
  assert.equal(isAuthProviderEnabled("google", undefined), false);
  assert.equal(isAuthProviderEnabled("google", "github,google"), true);
  assert.equal(isAuthProviderEnabled("azure", "github,google"), false);
});
