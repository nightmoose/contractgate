import { redirect } from "next/navigation";

// /try has one tryout today. Redirect instead of a landing page until
// there's a second one to list.
export default function TryPage() {
  redirect("/try/agent-gates");
}
