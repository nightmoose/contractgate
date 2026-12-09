import { NextResponse } from "next/server";
import { createClient, type SupabaseClient } from "@supabase/supabase-js";
import { supabaseServerUrl } from "@/lib/supabase/env";

const DEFAULT_FROM = "DataContractGate Alerts <alerts@nightmoose.com>";
const CLAIM_LIMIT = 50;

type ActivityRow = {
  id: number;
  user_id: string;
  event: string;
  provider: string | null;
  created_at: string;
};

function serviceClient(): SupabaseClient {
  return createClient(
    supabaseServerUrl(),
    process.env.SUPABASE_SERVICE_ROLE_KEY ?? "",
    { auth: { persistSession: false, autoRefreshToken: false } }
  );
}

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

async function releaseClaim(supabase: SupabaseClient, ids: number[]): Promise<void> {
  if (ids.length === 0) return;
  const { error } = await supabase
    .from("auth_activity")
    .update({ alerted_at: null })
    .in("id", ids);
  if (error) {
    console.error("[auth-activity] failed to release claim");
  }
}

async function lookupEmail(supabase: SupabaseClient, userId: string): Promise<string> {
  try {
    const { data, error } = await supabase.auth.admin.getUserById(userId);
    if (error || !data?.user?.email) return "deleted user";
    return data.user.email;
  } catch {
    return "deleted user";
  }
}

export async function GET() {
  return new NextResponse(null, { status: 405 });
}

export async function POST() {
  const supabase = serviceClient();
  const { data, error } = await supabase.rpc("claim_auth_activity_batch", {
    p_limit: CLAIM_LIMIT,
  });

  if (error) {
    console.error("[auth-activity] claim failed");
    return NextResponse.json({ error: "claim failed" }, { status: 500 });
  }

  const rows = (data ?? []) as ActivityRow[];
  if (rows.length === 0) {
    return NextResponse.json({ sent: 0 });
  }

  const ids = rows.map((row) => row.id);
  const to = process.env.AUTH_ALERT_TO;
  const apiKey = process.env.RESEND_API_KEY;
  if (!to || !apiKey) {
    console.error("[auth-activity] AUTH_ALERT_TO or RESEND_API_KEY is unset");
    await releaseClaim(supabase, ids);
    return NextResponse.json({ error: "alert email is not configured" }, { status: 503 });
  }

  const from = process.env.AUTH_ALERT_FROM || DEFAULT_FROM;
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
    res = await fetch("https://api.resend.com/emails", {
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
    return NextResponse.json({ error: "alert delivery failed" }, { status: 502 });
  }

  if (!res.ok) {
    console.error("[auth-activity] alert delivery failed", res.status);
    await releaseClaim(supabase, ids);
    return NextResponse.json({ error: "alert delivery failed" }, { status: 502 });
  }

  return NextResponse.json({ sent: rows.length });
}
