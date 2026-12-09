const DEFAULT_FROM = "DataContractGate Alerts <alerts@nightmoose.com>";
const CLAIM_LIMIT = 50;

type ActivityRow = {
  id: number;
  user_id: string;
  event: string;
  provider: string | null;
  created_at: string;
};

type QueryError = { message?: string } | null;

export type AuthActivityClient = {
  rpc: (
    fn: string,
    args: { p_limit: number }
  ) => PromiseLike<{ data: unknown; error: QueryError }>;
  from: (table: string) => {
    update: (values: { alerted_at: null }) => {
      in: (column: string, ids: number[]) => PromiseLike<{ error: QueryError }>;
    };
  };
  auth: {
    admin: {
      getUserById: (id: string) => PromiseLike<{
        data: { user: { email?: string | null } | null } | null;
        error: unknown;
      }>;
    };
  };
};

export type AuthActivityEnv = {
  AUTH_ALERT_TO?: string;
  RESEND_API_KEY?: string;
  AUTH_ALERT_FROM?: string;
};

export type AuthActivityResult = {
  status: number;
  body: { sent?: number; error?: string };
};

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function formatUtc(d: Date): string {
  return d.toISOString().replace("T", " ").replace(/\.\d{3}Z$/, " UTC");
}

function formatNewYork(d: Date): string {
  const parts = new Intl.DateTimeFormat("en-US", {
    timeZone: "America/New_York",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hourCycle: "h23",
    timeZoneName: "short",
  }).formatToParts(d);
  const get = (type: Intl.DateTimeFormatPartTypes) =>
    parts.find((p) => p.type === type)?.value ?? "";
  return `${get("year")}-${get("month")}-${get("day")} ${get("hour")}:${get("minute")}:${get("second")} ${get("timeZoneName")}`;
}

function countLabel(count: number, singular: string, plural: string): string {
  return `${count} ${count === 1 ? singular : plural}`;
}

async function releaseClaim(supabase: AuthActivityClient, ids: number[]): Promise<void> {
  if (ids.length === 0) return;
  const { error } = await supabase
    .from("auth_activity")
    .update({ alerted_at: null })
    .in("id", ids);
  if (error) {
    console.error("[auth-activity] failed to release claim");
  }
}

async function lookupEmail(supabase: AuthActivityClient, userId: string): Promise<string> {
  try {
    const { data, error } = await supabase.auth.admin.getUserById(userId);
    if (error || !data?.user?.email) return "deleted user";
    return data.user.email;
  } catch {
    return "deleted user";
  }
}

export async function handleAuthActivityAlert(deps: {
  supabase: AuthActivityClient;
  fetch: typeof fetch;
  env: AuthActivityEnv;
}): Promise<AuthActivityResult> {
  const { supabase, fetch: fetchImpl, env } = deps;
  const { data, error } = await supabase.rpc("claim_auth_activity_batch", {
    p_limit: CLAIM_LIMIT,
  });

  if (error) {
    console.error("[auth-activity] claim failed");
    return { status: 500, body: { error: "claim failed" } };
  }

  const rows = (data ?? []) as ActivityRow[];
  if (rows.length === 0) {
    return { status: 200, body: { sent: 0 } };
  }

  const ids = rows.map((row) => row.id);
  const to = env.AUTH_ALERT_TO;
  const apiKey = env.RESEND_API_KEY;
  if (!to || !apiKey) {
    console.error("[auth-activity] AUTH_ALERT_TO or RESEND_API_KEY is unset");
    await releaseClaim(supabase, ids);
    return { status: 503, body: { error: "alert email is not configured" } };
  }

  const from = env.AUTH_ALERT_FROM || DEFAULT_FROM;
  const lines: string[] = [];
  let signups = 0;
  let signins = 0;

  for (const row of rows) {
    if (row.event === "signup") signups += 1;
    else signins += 1;
    const email = await lookupEmail(supabase, row.user_id);
    const when = new Date(row.created_at);
    const provider = row.provider ?? "unknown";
    lines.push(
      `<li>${escapeHtml(row.event)} via ${escapeHtml(provider)}: ${escapeHtml(email)}, ${escapeHtml(formatUtc(when))}, ${escapeHtml(formatNewYork(when))}</li>`
    );
  }

  const subject = `DataContractGate: ${countLabel(signups, "signup", "signups")}, ${countLabel(signins, "sign-in", "sign-ins")}`;
  const html = `<p>${escapeHtml(subject)}</p><ul>${lines.join("")}</ul>`;

  let res: Response;
  try {
    res = await fetchImpl("https://api.resend.com/emails", {
      method: "POST",
      headers: {
        Authorization: `Bearer ${apiKey}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        from,
        to: [to],
        subject,
        html,
      }),
    });
  } catch {
    console.error("[auth-activity] alert delivery failed");
    await releaseClaim(supabase, ids);
    return { status: 502, body: { error: "alert delivery failed" } };
  }

  if (!res.ok) {
    console.error("[auth-activity] alert delivery failed", res.status);
    await releaseClaim(supabase, ids);
    return { status: 502, body: { error: "alert delivery failed" } };
  }

  return { status: 200, body: { sent: rows.length } };
}
