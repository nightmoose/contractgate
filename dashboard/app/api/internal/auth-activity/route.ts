import { NextResponse } from "next/server";
import { createClient } from "@supabase/supabase-js";
import { handleAuthActivityAlert } from "@/lib/auth-activity-alert";
import { supabaseServerUrl } from "@/lib/supabase/env";

export async function GET() {
  return new NextResponse(null, { status: 405 });
}

export async function POST() {
  const supabase = createClient(supabaseServerUrl(), process.env.SUPABASE_SERVICE_ROLE_KEY ?? "", {
    auth: { persistSession: false, autoRefreshToken: false },
  });
  const result = await handleAuthActivityAlert({
    supabase,
    fetch: globalThis.fetch,
    env: {
      AUTH_ALERT_TO: process.env.AUTH_ALERT_TO,
      RESEND_API_KEY: process.env.RESEND_API_KEY,
      AUTH_ALERT_FROM: process.env.AUTH_ALERT_FROM,
    },
  });
  return NextResponse.json(result.body, { status: result.status });
}
