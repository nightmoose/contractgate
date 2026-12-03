"use client";

import { useBrand } from "@/components/BrandProvider";
import type { SuggestNeighbor } from "@/lib/contract-search";

export function SimilarContractsList({
  neighbors,
  onOpenContract,
}: {
  neighbors: SuggestNeighbor[];
  onOpenContract?: (contractId: string) => void;
}) {
  const aisg = useBrand() === "aisg";
  if (neighbors.length === 0) return null;

  const heading = aisg
    ? "Similar tool-call schemas already exist"
    : "Similar contracts already exist";

  return (
    <div className="rounded-lg border border-amber-800/40 bg-amber-900/15 p-3 space-y-2">
      <p className="text-xs font-medium text-amber-300">{heading}</p>
      <ul className="space-y-1">
        {neighbors.map((n) => (
          <li key={n.contract_id}>
            {onOpenContract ? (
              <button
                type="button"
                onClick={() => onOpenContract(n.contract_id)}
                className="text-sm text-amber-100 hover:text-white underline-offset-2 hover:underline"
              >
                {n.name}
              </button>
            ) : (
              <span className="text-sm text-amber-100">{n.name}</span>
            )}
            <span className="text-xs text-amber-500/80 ml-2 font-mono">
              {Math.round(n.similarity * 100)}%
            </span>
            {n.overlapping_fields.length > 0 && (
              <span className="text-[10px] text-amber-600/80 ml-2">
                overlaps: {n.overlapping_fields.slice(0, 5).join(", ")}
              </span>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}