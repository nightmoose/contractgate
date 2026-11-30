import type { Metadata } from "next";
import { pageMeta } from "@/lib/page-meta";

export const metadata: Metadata = pageMeta(
  "Repeat-run route check",
  "Rerun an agent case N times and fail the release if any run skipped a required tool or broke step ordering.",
);

export default function Layout({ children }: { children: React.ReactNode }) {
  return children;
}
