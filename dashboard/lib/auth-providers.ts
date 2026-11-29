// Which OAuth buttons the login/signup pages render. Google, Microsoft, and
// GitLab are not registered in Supabase yet, so they must stay hidden until
// NEXT_PUBLIC_AUTH_PROVIDERS opts them in on a deploy where the matching
// Supabase provider is also enabled. Unset or empty keeps today's
// GitHub-only behavior.
export const AUTH_PROVIDER_IDS = ["github", "google", "azure", "gitlab"] as const;

export type AuthProviderId = (typeof AUTH_PROVIDER_IDS)[number];

const DEFAULT_PROVIDERS: readonly AuthProviderId[] = ["github"];

function isAuthProviderId(value: string): value is AuthProviderId {
  return (AUTH_PROVIDER_IDS as readonly string[]).includes(value);
}

// Comma-separated, trimmed, lowercased; unknown tokens are dropped. Falls
// back to the GitHub-only default when unset, empty, or nothing recognized
// survives filtering.
export function parseAuthProviders(raw: string | null | undefined): AuthProviderId[] {
  const tokens = (raw ?? "")
    .split(",")
    .map((token) => token.trim().toLowerCase())
    .filter(isAuthProviderId);
  const ids = [...new Set(tokens)];
  return ids.length > 0 ? ids : [...DEFAULT_PROVIDERS];
}

export function isAuthProviderEnabled(id: AuthProviderId, raw: string | null | undefined): boolean {
  return parseAuthProviders(raw).includes(id);
}
