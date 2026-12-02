"use client";

import type { ConflictCandidate, DuplicateCandidate } from "@/lib/contract-search";

export function PromoteSearchWarning({
  duplicates,
  conflicts,
}: {
  duplicates: DuplicateCandidate[];
  conflicts: ConflictCandidate[];
}) {
  if (duplicates.length === 0 && conflicts.length === 0) return null;

  return (
    <div className="rounded-lg border border-amber-700/50 bg-amber-900/20 p-3 space-y-2 text-xs text-amber-200/90">
      <p className="font-medium text-amber-300">Search flagged similar contracts (not blocking)</p>
      {duplicates.length > 0 && (
        <div>
          <p className="text-amber-400/90 mb-1">Likely duplicates</p>
          <ul className="list-disc list-inside text-slate-400 space-y-0.5">
            {duplicates.map((d) => (
              <li key={d.contract_id}>
                {d.name}{" "}
                <span className="font-mono text-slate-500">
                  ({Math.round(d.similarity * 100)}%)
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
      {conflicts.length > 0 && (
        <div>
          <p className="text-red-400/90 mb-1">Likely conflicts</p>
          <ul className="list-disc list-inside text-slate-400 space-y-0.5">
            {conflicts.map((c) => (
              <li key={c.contract_id}>
                {c.name}{" "}
                <span className="font-mono text-slate-500">
                  ({Math.round(c.similarity * 100)}%)
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}