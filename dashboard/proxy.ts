import { createServerClient } from "@supabase/ssr";
import { NextResponse, type NextRequest } from "next/server";
import { DEMO_MODE } from "@/lib/demo";
import { BRAND_COOKIE } from "@/lib/brand";
import { VISITOR_AUTH_HEADER, VISITOR_PATH_HEADER } from "@/lib/logged-out-cta";
import { supabaseServerUrl } from "@/lib/supabase/env";

// Routes that don't require authentication at the middleware level.
// Pages that use <AuthGate> for client-side gating are listed here so the
// middleware doesn't hard-redirect them — they show a compelling preview to
// unauthenticated visitors instead of a bare login wall.
const PUBLIC_ROUTES = [
  "/auth/login",
  "/auth/signup",
  "/auth/callback",
  "/auth/forgot",
  // Email links land here with a token_hash. The page only renders a form;
  // verifyOtp runs on submit, so the visitor is still anonymous on GET.
  "/auth/confirm",
  // Reached after confirm, or from an older PKCE recovery link, before a
  // session exists. A failed exchange leaves the visitor anonymous here too.
  "/auth/reset",
  "/pricing",
  // Legal pages: linked from signup and from directory listings, so they must
  // be readable before an account exists.
  "/privacy",
  "/terms",
  "/docs",
  // Public contract catalog (RFC public-catalog phase 1). SSR, no AuthGate.
  // "/catalog" also covers "/catalog/{slug}" and "/catalog/{slug}/fork" via the
  // prefix check in isPublic(). The signed-in library at "/catalog/library" and
  // the fork step gate themselves client-side (AuthGate / session redirect).
  "/catalog",
  // Agent-facing markdown listing of the catalog, generated from the API.
  "/catalog.md",
  // AuthGate pages — show feature preview to unauthenticated users
  "/",
  "/contracts",
  "/audit",
  "/playground",
  // Public, no-login gate tryouts (agent self-check gates). SSR-ish client
  // page, no AuthGate, same anonymous-friendly shape as /playground.
  "/try",
  // /account is NOT public: signed-out visitors go to sign-in instead of a
  // sample page with made-up keys (tester polish round).
  // RFC-089 agent-facing docs. These MUST be reachable anonymously — the whole
  // point is that Claude/Cursor/Codex fetch them without credentials. Also
  // listed here as defense in depth: the matcher below already excludes them,
  // but a future matcher edit shouldn't silently re-gate them.
  "/llms.txt",
  "/llm-integration.md",
  "/mcp-reference.md",
  "/llm-output-validation.md",
  "/llm-sdk-reference.md",
];

// Top-level segments that have an app/ route. Anything else is a real 404:
// let Next render not-found.tsx (status 404) instead of 307-ing anonymous
// visitors to sign-in, which made unknown URLs end in a 200 (tester polish
// round). Keep in sync with app/ (one entry per top-level directory).
const KNOWN_TOP_LEVEL = new Set([
  "", "account", "api", "audit", "auth", "billing", "catalog", "contracts", "docs",
  "playground", "pricing", "privacy", "scaffold", "scorecard", "terms", "try",
  "usage", "workbench",
  // app/catalog.md/route.ts serves /catalog.md. The auth matcher already
  // excludes *.md, so this never gates; listed to keep check-known-routes.mjs
  // (which scans app/ top-level dirs) green.
  "catalog.md",
]);

function isKnownRoute(pathname: string) {
  return KNOWN_TOP_LEVEL.has(pathname.split("/")[1] ?? "");
}

function isPublic(pathname: string) {
  return PUBLIC_ROUTES.some((r) => pathname === r || pathname.startsWith(r + "/"));
}

function userlessNeedsLogin(pathname: string) {
  return !isPublic(pathname) && isKnownRoute(pathname);
}

function loginRedirect(request: NextRequest) {
  const url = request.nextUrl.clone();
  url.pathname = "/auth/login";
  url.searchParams.set("next", request.nextUrl.pathname);
  return NextResponse.redirect(url);
}

// The layout reads these on the forwarded request so a logged-out visitor
// gets Sign up / Sign in in the first HTML. Overwrites any client-supplied
// value. Not used to authorize anything.
function stampVisitor(request: NextRequest, authed: boolean) {
  const path = encodeURI(request.nextUrl.pathname + request.nextUrl.search);
  request.headers.set(VISITOR_PATH_HEADER, path);
  request.headers.set(VISITOR_AUTH_HEADER, authed ? "1" : "0");
}

// Rebuild the forwarded response after the stamp. Session refresh may already
// have queued Set-Cookie on `previous`; those strings are copied intact so
// cookie options survive.
function nextWithVisitor(request: NextRequest, previous: NextResponse): NextResponse {
  const response = NextResponse.next({ request });
  for (const cookie of previous.headers.getSetCookie()) {
    response.headers.append("set-cookie", cookie);
  }
  return response;
}

// Removed 2026-08-13: an in-memory token bucket (10 req / 5 min per IP) that
// covered /api/auth/* and /auth/callback.
//
// It was removed rather than tuned. The bucket lived in per-instance memory, so
// across Vercel's function instances it never was a real ceiling — a
// distributed bot barely felt it. Meanwhile /auth/callback is the email
// confirmation hop, and mobile carriers and offices put many users behind one
// NAT IP, so genuine signups could collectively trip it and receive a raw JSON
// 429. Real availability risk in exchange for protection Supabase already
// applies server-side on its auth endpoints. Tune limits there if bots return.

// The Rust gateway. Every published client (MCP server, SDK examples, the agent
// playbook, the Zapier connector) defaults to app.datacontractgate.com, which is
// this Next.js app — so API calls arriving here are proxied, not redirected. A
// 307 to /auth/login turns a POST into a GET (Zapier saw HTTP 405), and GET
// /contracts returned this app's HTML page with a 200.
const API_ORIGIN = process.env.CONTRACTGATE_API_ORIGIN || "https://api.datacontractgate.com";

// A browser loading a dashboard page never sends an API key header; an API
// client always does. /v1/* has no dashboard page, so it is always the API.
function isApiRequest(request: NextRequest) {
  return request.headers.has("x-api-key") || request.nextUrl.pathname.startsWith("/v1/");
}

// ?product=aischemagate (every link from aischemagate.com) remembers the
// visitor's product so sign-up, sign-in and the dashboard stay AISchemaGate-
// branded across pages. Set on the request too, so this very render's server
// components (root layout) already see it.
export async function proxy(request: NextRequest) {
  const product = request.nextUrl.searchParams.get("product");
  const brandChange =
    product === "aischemagate" ? "aisg" : product === "datacontractgate" ? "dcg" : null;
  if (brandChange === "aisg") request.cookies.set(BRAND_COOKIE, "aisg");
  if (brandChange === "dcg") request.cookies.delete(BRAND_COOKIE);

  const response = await route(request);

  if (brandChange === "aisg") {
    response.cookies.set(BRAND_COOKIE, "aisg", {
      path: "/",
      maxAge: 60 * 60 * 24 * 30,
      sameSite: "lax",
      secure: true,
    });
  } else if (brandChange === "dcg") {
    response.cookies.delete(BRAND_COOKIE);
  }
  return response;
}

async function route(request: NextRequest): Promise<NextResponse> {
  if (isApiRequest(request)) {
    const target = new URL(request.nextUrl.pathname + request.nextUrl.search, API_ORIGIN);
    return NextResponse.rewrite(target);
  }

  // The hosted stream demo was retired in favour of a local Docker demo. Keep
  // the old URL working by sending it to the playground, the closest live
  // equivalent. Covers both `/stream-demo` and any `/stream-demo/...` deep link.
  if (
    request.nextUrl.pathname === "/stream-demo" ||
    request.nextUrl.pathname.startsWith("/stream-demo/")
  ) {
    const url = request.nextUrl.clone();
    url.pathname = "/playground";
    url.search = "";
    return NextResponse.redirect(url);
  }

  // Stripe webhooks are unauthenticated server-to-server POSTs (verified by
  // signature in the route handler, not by a Supabase session). They must skip
  // the auth gate, or the middleware 307-redirects them to /auth/login and the
  // event is never processed.
  if (request.nextUrl.pathname.startsWith("/api/stripe/webhooks")) {
    return NextResponse.next({ request });
  }

  // pg_cron posts here with an empty body and no session. The handler emails
  // only the owner address from AUTH_ALERT_TO. It must skip the session gate.
  if (request.nextUrl.pathname === "/api/internal/auth-activity") {
    return NextResponse.next({ request });
  }

  // Slack Events API and announce endpoint are unauthenticated server-to-server
  // POSTs. The events route verifies Slack's HMAC signature; the announce route
  // uses a shared secret. Both must bypass the Supabase session gate.
  if (request.nextUrl.pathname.startsWith("/api/slack/")) {
    return NextResponse.next({ request });
  }

  // Demo mode: no Supabase env vars required — skip auth entirely.
  if (DEMO_MODE) {
    return NextResponse.next({ request });
  }

  // No Auth project configured: there cannot be a session. Treat the visitor
  // as logged out (header + the same login redirect) instead of failing the
  // request inside createServerClient.
  if (!supabaseServerUrl() || !process.env.NEXT_PUBLIC_SUPABASE_ANON_KEY) {
    stampVisitor(request, false);
    const { pathname } = request.nextUrl;
    if (!userlessNeedsLogin(pathname)) return NextResponse.next({ request });
    return loginRedirect(request);
  }

  let supabaseResponse = NextResponse.next({ request });

  const supabase = createServerClient(
    supabaseServerUrl(),
    process.env.NEXT_PUBLIC_SUPABASE_ANON_KEY!,
    {
      cookies: {
        getAll() {
          return request.cookies.getAll();
        },
        setAll(cookiesToSet) {
          cookiesToSet.forEach(({ name, value }) =>
            request.cookies.set(name, value)
          );
          supabaseResponse = NextResponse.next({ request });
          cookiesToSet.forEach(({ name, value, options }) =>
            supabaseResponse.cookies.set(name, value, options)
          );
        },
      },
    }
  );

  // Refresh session — MUST be called before any redirect logic
  const { data: { user } } = await supabase.auth.getUser();

  // Stamp after getUser, then rebuild so this request's render sees it.
  // setAll may already have created supabaseResponse; nextWithVisitor keeps
  // its Set-Cookie values.
  stampVisitor(request, !!user);

  const { pathname } = request.nextUrl;

  // Redirect unauthenticated users to login
  if (!user && userlessNeedsLogin(pathname)) {
    return loginRedirect(request);
  }

  // Redirect authenticated users away from auth pages. /auth/reset is exempt:
  // a password-recovery session is a real session, and bouncing it to / would
  // make the new password impossible to set. /auth/confirm is exempt so a
  // person who is already signed in can still open an email link; the form
  // POST is this same path, and a redirect would drop it.
  if (
    user &&
    pathname.startsWith("/auth/") &&
    pathname !== "/auth/callback" &&
    pathname !== "/auth/confirm" &&
    pathname !== "/auth/reset"
  ) {
    const url = request.nextUrl.clone();
    url.pathname = "/";
    return NextResponse.redirect(url);
  }

  return nextWithVisitor(request, supabaseResponse);
}

export const config = {
  matcher: [
    // The extension list must cover every static file served from public/.
    // txt/md/xml added 2026-08-14: without them the middleware redirected
    // /llms.txt, /llm-integration.md, /robots.txt and /sitemap.xml to
    // /auth/login for anonymous requests — i.e. for every coding agent and
    // every crawler, which is precisely the audience those files exist for.
    // A logged-in browser sailed through, which is why it went unnoticed.
    "/((?!_next/static|_next/image|_vercel|favicon.ico|logo.png|logo.svg|.*\\.(?:svg|png|jpg|jpeg|gif|webp|txt|md|xml)$).*)",
  ],
};
