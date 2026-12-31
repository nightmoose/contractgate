"use client";

/**
 * Thin client boundary that lazy-loads OrgProvider (and FirstKeyPanel) with
 * ssr:false.
 *
 * next/dynamic with ssr:false is only allowed inside Client Components.
 * layout.tsx is a Server Component, so the dynamic() call lives here instead,
 * and layout.tsx imports this wrapper.
 *
 * FirstKeyPanel rides along here (rather than getting its own layout.tsx
 * line) so it mounts once, globally, regardless of which page an auth
 * redirect lands the user on — see FirstKeyPanel's own doc comment for the
 * eligibility gating.
 */

import dynamic from "next/dynamic";

const OrgProvider = dynamic(() => import("@/components/OrgProvider"), {
  ssr: false,
});

const FirstKeyPanel = dynamic(() => import("@/components/FirstKeyPanel"), {
  ssr: false,
});

export default function ClientOrgProvider() {
  return (
    <>
      <OrgProvider />
      <FirstKeyPanel />
    </>
  );
}
