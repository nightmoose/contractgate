"use client";

import { useRef, useState, Suspense } from "react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { createClient } from "@/lib/supabase/client";
import { callbackRedirectUrl, signupUserMetadata, withAuthReturn } from "@/lib/auth-email-link";
import { parseAuthProviders, type AuthProviderId } from "@/lib/auth-providers";
import { AuthCaptcha, captchaEnabled, type AuthCaptchaHandle } from "@/components/AuthCaptcha";
import BrandWordmark, { BrandTagline } from "@/components/BrandWordmark";

const enabledProviders = parseAuthProviders(process.env.NEXT_PUBLIC_AUTH_PROVIDERS);

// Bot defence: Turnstile verified by Supabase Auth itself (bots calling the
// Auth API directly can't skip it), plus the honeypot below. The Aug 2026
// outage came from a test-key fallback and an app-side check; AuthCaptcha has
// neither. See docs/auth-reference.md for the rollout order.

function SignupForm() {
  const searchParams = useSearchParams();
  const nextRaw = searchParams.get("next");
  const productRaw = searchParams.get("product");
  const signInHref = withAuthReturn("/auth/login", nextRaw, productRaw);
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [displayName, setDisplayName] = useState("");
  // Honeypot. Deliberately NOT named website/url/company: password managers and
  // browser autofill recognise those and would fill this hidden input for a real
  // user, who would then get a fake "check your email" and never receive one.
  const [hpField, setHpField] = useState("");
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [oauthLoading, setOauthLoading] = useState<AuthProviderId | null>(null);
  const [emailSent, setEmailSent] = useState(false);
  const [captchaToken, setCaptchaToken] = useState<string>();
  const captcha = useRef<AuthCaptchaHandle>(null);

  // GitHub OAuth returns through /auth/callback, which reads next and product.
  // The confirmation email does not: its template is token_hash HTML and
  // ignores emailRedirectTo, so the return path also goes in user metadata
  // (signup_next) for supabase/templates/confirmation.html. Only same-app
  // paths are accepted; an external next falls back to "/".
  function callbackRedirect() {
    return callbackRedirectUrl(location.origin, nextRaw, productRaw);
  }

  async function handleOAuthSignUp(provider: AuthProviderId) {
    setError("");
    setOauthLoading(provider);
    const supabase = createClient();
    const { error: authError } = await supabase.auth.signInWithOAuth({
      provider,
      options: {
        redirectTo: callbackRedirect(),
        ...(provider === "azure" ? { scopes: "email openid profile" } : {}),
      },
    });
    if (authError) {
      setError(authError.message);
      setOauthLoading(null);
    }
    // On success Supabase redirects — no manual push needed.
  }

  async function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    setError("");

    // Honeypot: bots fill every field including hidden ones. Pretend success
    // so the bot gets no signal to distinguish this from a real signup.
    if (hpField) {
      setEmailSent(true);
      return;
    }

    if (password.length < 8) {
      setError("Password must be at least 8 characters.");
      return;
    }

    setLoading(true);

    const supabase = createClient();

    const { error: authError } = await supabase.auth.signUp({
      email,
      password,
      options: {
        data: signupUserMetadata({
          displayName,
          email,
          next: nextRaw,
          product: productRaw,
        }),
        // The confirmation email must use the token_hash template (see
        // supabase/templates/confirmation.html), not {{ .ConfirmationURL }}.
        // That template reads signup_next and product from the metadata above.
        // emailRedirectTo remains the allow-listed /auth/callback URL, which
        // GitHub OAuth uses as well.
        emailRedirectTo: callbackRedirect(),
        captchaToken,
      },
    });
    captcha.current?.reset();

    if (authError) {
      setError(authError.message);
      setLoading(false);
    } else {
      setEmailSent(true);
    }
  }

  if (emailSent) {
    return (
      <div className="min-h-screen bg-[#0a0d12] flex items-center justify-center px-4">
        <div className="w-full max-w-sm text-center">
          <div className="text-4xl mb-4">📬</div>
          <h1 className="text-xl font-semibold text-slate-100 mb-2">Check your email</h1>
          <p className="text-slate-400 text-sm mb-6">
            We sent a confirmation link to{" "}
            <span className="text-slate-200">{email}</span>. Click it to activate your account.
          </p>
          <Link href={signInHref} className="text-green-400 hover:text-green-300 text-sm">
            Back to sign in
          </Link>
        </div>
      </div>
    );
  }

  return (
    <div className="min-h-screen bg-[#0a0d12] flex items-center justify-center px-4">
      <div className="w-full max-w-sm">
        {/* Logo */}
        <div className="text-center mb-8">
          <Link href="/" className="inline-block">
            <BrandWordmark />
          </Link>
          <BrandTagline className="mt-1 text-xs text-slate-500" />
        </div>

        <div className="bg-[#111827] border border-[#1f2937] rounded-xl p-8">
          <h1 className="text-xl font-semibold text-slate-100 mb-2">Create your account</h1>
          <p className="text-sm text-slate-500 mb-6">
            Cloud Free needs no credit card. The Pro trial asks for one at checkout.
          </p>

          {/* GitHub OAuth */}
          <button
            type="button"
            onClick={() => handleOAuthSignUp("github")}
            disabled={oauthLoading !== null || loading}
            className="w-full flex items-center justify-center gap-2.5 bg-[#24292e] hover:bg-[#2f363d] disabled:opacity-50 disabled:cursor-not-allowed text-white rounded-lg px-4 py-2.5 text-sm font-medium transition-colors border border-[#374151] mb-4"
          >
            <svg height="18" viewBox="0 0 16 16" width="18" fill="currentColor" aria-hidden="true">
              <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z" />
            </svg>
            {oauthLoading === "github" ? "Redirecting…" : "Sign up with GitHub"}
          </button>

          {/* Google OAuth */}
          {enabledProviders.includes("google") && (
            <button
              type="button"
              onClick={() => handleOAuthSignUp("google")}
              disabled={oauthLoading !== null || loading}
              className="w-full flex items-center justify-center gap-2.5 bg-white hover:bg-slate-100 disabled:opacity-50 disabled:cursor-not-allowed text-[#1f1f1f] rounded-lg px-4 py-2.5 text-sm font-medium transition-colors border border-[#dadce0] mb-4"
            >
              {/* Google mark SVG */}
              <svg height="18" width="18" viewBox="0 0 18 18" aria-hidden="true">
                <path
                  fill="#4285F4"
                  d="M17.64 9.2045c0-.6381-.0573-1.2518-.1636-1.8409H9v3.4818h4.8436c-.2086 1.125-.8427 2.0782-1.7959 2.7164v2.2581h2.9087c1.7018-1.5668 2.6836-3.874 2.6836-6.6154z"
                />
                <path
                  fill="#34A853"
                  d="M9 18c2.43 0 4.4673-.8059 5.9564-2.1818l-2.9087-2.2581c-.8059.5409-1.8368.8591-3.0477.8591-2.3437 0-4.3282-1.5831-5.0359-3.7104H.9573v2.3318C2.4382 15.9832 5.4818 18 9 18z"
                />
                <path
                  fill="#FBBC05"
                  d="M3.9641 10.71c-.1818-.5409-.2855-1.1182-.2855-1.71s.1036-1.1691.2855-1.71V4.9582H.9573C.3477 6.1731 0 7.5477 0 9s.3477 2.8269.9573 4.0418L3.9641 10.71z"
                />
                <path
                  fill="#EA4335"
                  d="M9 3.5795c1.3214 0 2.5077.4541 3.4405 1.346l2.5813-2.5814C13.4632.8918 11.4259 0 9 0 5.4818 0 2.4382 2.0168.9573 4.9582L3.9641 7.29C4.6718 5.1627 6.6563 3.5795 9 3.5795z"
                />
              </svg>
              {oauthLoading === "google" ? "Redirecting…" : "Continue with Google"}
            </button>
          )}

          {/* Microsoft (Azure AD) OAuth */}
          {enabledProviders.includes("azure") && (
            <button
              type="button"
              onClick={() => handleOAuthSignUp("azure")}
              disabled={oauthLoading !== null || loading}
              className="w-full flex items-center justify-center gap-2.5 bg-[#2f2f2f] hover:bg-[#3c3c3c] disabled:opacity-50 disabled:cursor-not-allowed text-white rounded-lg px-4 py-2.5 text-sm font-medium transition-colors border border-[#374151] mb-4"
            >
              {/* Microsoft mark SVG */}
              <svg height="18" width="18" viewBox="0 0 21 21" aria-hidden="true">
                <rect x="1" y="1" width="9" height="9" fill="#f25022" />
                <rect x="11" y="1" width="9" height="9" fill="#7fba00" />
                <rect x="1" y="11" width="9" height="9" fill="#00a4ef" />
                <rect x="11" y="11" width="9" height="9" fill="#ffb900" />
              </svg>
              {oauthLoading === "azure" ? "Redirecting…" : "Continue with Microsoft"}
            </button>
          )}

          {/* GitLab OAuth */}
          {enabledProviders.includes("gitlab") && (
            <button
              type="button"
              onClick={() => handleOAuthSignUp("gitlab")}
              disabled={oauthLoading !== null || loading}
              className="w-full flex items-center justify-center gap-2.5 bg-[#fc6d26] hover:bg-[#e24329] disabled:opacity-50 disabled:cursor-not-allowed text-white rounded-lg px-4 py-2.5 text-sm font-medium transition-colors border border-[#e24329] mb-4"
            >
              {/* GitLab mark SVG */}
              <svg height="18" width="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M23.6004 9.5927l-.0337-.0862L20.3.9814a.851.851 0 00-.3362-.4055.8748.8748 0 00-.9997.0539.8748.8748 0 00-.29.4452l-2.2057 6.748H7.5375l-2.2057-6.748a.8573.8573 0 00-.29-.4453.8748.8748 0 00-.9997-.0539.8585.8585 0 00-.3362.4055L.4332 9.5065l-.0325.0862a6.0657 6.0657 0 002.0119 7.0105l.0113.0087.03.0213 4.9895 3.7355 2.4707 1.8683 1.505 1.1375a1.0085 1.0085 0 001.2227 0l1.505-1.1375 2.4707-1.8683 5.0195-3.7568.0125-.01a6.0646 6.0646 0 002.0007-7.0003z" />
              </svg>
              {oauthLoading === "gitlab" ? "Redirecting…" : "Continue with GitLab"}
            </button>
          )}

          {/* Divider */}
          <div className="flex items-center gap-3 mb-4">
            <div className="flex-1 h-px bg-[#1f2937]" />
            <span className="text-xs text-slate-600">or sign up with email</span>
            <div className="flex-1 h-px bg-[#1f2937]" />
          </div>

          <form onSubmit={handleSubmit} className="space-y-4">
            {/* Honeypot — hidden from real users, bots fill every field.
                The name must stay meaningless: autofill targets website/url/
                company and would silently trip this for a genuine user. */}
            <label htmlFor="hp_field" className="sr-only">
              Leave this field empty
            </label>
            <input
              id="hp_field"
              type="text"
              name="hp_field"
              value={hpField}
              onChange={(e) => setHpField(e.target.value)}
              style={{ display: "none" }}
              tabIndex={-1}
              autoComplete="off"
              aria-label="Leave this field empty"
            />

            <div>
              <label className="block text-sm text-slate-400 mb-1.5" htmlFor="name">
                Your name <span className="text-slate-600">(optional)</span>
              </label>
              <input
                id="name"
                type="text"
                autoComplete="name"
                value={displayName}
                onChange={(e) => setDisplayName(e.target.value)}
                className="w-full bg-[#0a0d12] border border-[#374151] rounded-lg px-3 py-2.5 text-sm text-slate-200 placeholder-slate-600 focus:outline-none focus:border-green-600 focus:ring-1 focus:ring-green-600/50 transition-colors"
                placeholder="Jane Smith"
              />
            </div>

            <div>
              <label className="block text-sm text-slate-400 mb-1.5" htmlFor="email">
                Email address
              </label>
              <input
                id="email"
                type="email"
                required
                autoComplete="email"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                className="w-full bg-[#0a0d12] border border-[#374151] rounded-lg px-3 py-2.5 text-sm text-slate-200 placeholder-slate-600 focus:outline-none focus:border-green-600 focus:ring-1 focus:ring-green-600/50 transition-colors"
                placeholder="you@company.com"
              />
            </div>

            <div>
              <label className="block text-sm text-slate-400 mb-1.5" htmlFor="password">
                Password
              </label>
              <input
                id="password"
                type="password"
                required
                autoComplete="new-password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                className="w-full bg-[#0a0d12] border border-[#374151] rounded-lg px-3 py-2.5 text-sm text-slate-200 placeholder-slate-600 focus:outline-none focus:border-green-600 focus:ring-1 focus:ring-green-600/50 transition-colors"
                placeholder="At least 8 characters"
              />
            </div>

            <AuthCaptcha ref={captcha} onToken={setCaptchaToken} />

            {error && (
              <div className="bg-red-900/20 border border-red-700/40 rounded-lg px-3 py-2.5 text-sm text-red-400">
                {error}
              </div>
            )}

            <button
              type="submit"
              disabled={loading || oauthLoading !== null || (captchaEnabled && !captchaToken)}
              className="w-full bg-green-600 hover:bg-green-500 disabled:opacity-50 disabled:cursor-not-allowed text-white rounded-lg px-4 py-2.5 text-sm font-medium transition-colors mt-2"
            >
              {loading ? "Creating account…" : "Create account"}
            </button>
          </form>

          <p className="mt-4 text-center text-xs text-slate-600">
            By signing up you agree to our{" "}
            <a href="/terms" className="text-slate-500 hover:text-slate-400">
              Terms of Service
            </a>
            .
          </p>

          <p className="mt-4 text-center text-sm text-slate-500">
            Already have an account?{" "}
            <Link href={signInHref} className="text-green-400 hover:text-green-300">
              Sign in
            </Link>
          </p>
        </div>
      </div>
    </div>
  );
}

export default function SignupPage() {
  return (
    <Suspense>
      <SignupForm />
    </Suspense>
  );
}
