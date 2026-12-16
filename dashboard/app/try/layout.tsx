import type { Metadata } from "next";
import { pageMeta } from "@/lib/page-meta";

export const metadata: Metadata = pageMeta(
  "Agent self-check gates",
  "Check an AI agent's status report, done claim, or outgoing post against a contract. No account needed.",
);

export default function Layout({ children }: { children: React.ReactNode }) {
  return children;
}
