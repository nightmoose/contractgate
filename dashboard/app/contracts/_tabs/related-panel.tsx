"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import Link from "next/link";
import { useBrand } from "@/components/BrandProvider";
import { localSearchUpgradeMessage } from "@/lib/contract-search-upgrade";
import {
  fetchSearchDuplicates,
  fetchSearchRelated,
  fetchSearchReindex,
  type ConflictCandidate,
  type DuplicateCandidate,
  type RelatedResultItem,
  type DuplicatesResponse,
  type RelatedResponse,
  type SearchCapability,
} from "@/lib/contract-search";
import { createLatestRequestTracker } from "@/lib/latest-request";

interface RelatedPanelProps {
  contractId: string;
  onOpenContract?: (contractId: string) => void;
}

function isAbortError(err: unknown): boolean {
  return err instanceof Error && err.name === "AbortError";
}

function pct(similarity: number): string {
  return `${Math.round(similarity * 100)}%`;
}

export function RelatedPanel({ contractId, onOpenContract }: RelatedPanelProps) {
  const aisg = useBrand() === "aisg";
  const [related, setRelated] = useState<RelatedResultItem[]>([]);
  const [duplicates, setDuplicates] = useState<DuplicateCandidate[]>([]);
  const [conflicts, setConflicts] = useState<ConflictCandidate[]>([]);
  const [upgrade, setUpgrade] = useState<string | null>(null);
  const [hidden, setHidden] = useState(false);
  const [notIndexed, setNotIndexed] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [reindexing, setReindexing] = useState(false);

  const trackerRef = useRef(createLatestRequestTracker());
  const controllerRef = useRef<AbortController | null>(null);

  const title = aisg
    ? "Related schemas"
    : "Related contracts";
  const intro = aisg
    ? "Find existing tool-call argument and result schemas before you write another pair. Similarity is lexical on stable field shapes."
    : "Related contracts by embedding similarity, plus likely duplicates and conflicts on overlapping fields.";

  const applyCapabilities = useCallback(
    (rel: SearchCapability<RelatedResponse>, dup: SearchCapability<DuplicatesResponse>) => {
      const disabled =
        rel.status === "disabled" ||
        (dup.status === "disabled" && rel.status !== "ok" && rel.status !== "not_indexed");
      if (disabled) {
        setHidden(true);
        return;
      }
      setHidden(false);
      setUpgrade(null);
      setNotIndexed(false);
      setMessage(null);

      if (rel.status === "plan_limit" || dup.status === "plan_limit") {
        const msg = rel.status === "plan_limit" ? rel.message : (dup as { message: string }).message;
        setUpgrade(localSearchUpgradeMessage(msg));
        setRelated([]);
        setDuplicates([]);
        setConflicts([]);
        return;
      }

      if (rel.status === "unavailable" || dup.status === "unavailable") {
        setMessage(
          rel.status === "unavailable"
            ? rel.message
            : (dup as { message: string }).message,
        );
        return;
      }

      if (rel.status === "not_indexed" || dup.status === "not_indexed") {
        setNotIndexed(true);
        setRelated([]);
        setDuplicates([]);
        setConflicts([]);
        return;
      }

      if (rel.status === "ok") {
        setRelated(rel.data.results);
      } else if (rel.status === "error") {
        setMessage(rel.message);
      }

      if (dup.status === "ok") {
        setDuplicates(dup.data.likely_duplicates);
        setConflicts(dup.data.likely_conflicts);
      } else if (dup.status === "error" && rel.status !== "ok") {
        setMessage(dup.message);
      }
    },
    [],
  );

  const load = useCallback(async () => {
    controllerRef.current?.abort();
    const controller = new AbortController();
    controllerRef.current = controller;
    const requestId = trackerRef.current.start();
    setLoading(true);
    setHidden(false);
    setUpgrade(null);
    setNotIndexed(false);
    setMessage(null);
    try {
      const [rel, dup] = await Promise.all([
        fetchSearchRelated(contractId, 10, controller.signal),
        fetchSearchDuplicates(contractId, controller.signal),
      ]);
      if (!trackerRef.current.isCurrent(requestId)) return;
      applyCapabilities(rel, dup);
    } catch (err) {
      if (!trackerRef.current.isCurrent(requestId) || isAbortError(err)) return;
      setMessage(err instanceof Error ? err.message : "Search request failed");
    } finally {
      if (trackerRef.current.isCurrent(requestId)) setLoading(false);
    }
  }, [contractId, applyCapabilities]);

  useEffect(() => {
    void load();
    return () => controllerRef.current?.abort();
  }, [load]);

  async function onReindex() {
    setReindexing(true);
    setMessage(null);
    try {
      const res = await fetchSearchReindex();
      if (res.status === "ok") {
        await load();
      } else if (res.status === "plan_limit") {
        setUpgrade(localSearchUpgradeMessage(res.message));
      } else if (res.status === "disabled") {
        setHidden(true);
      } else {
        setMessage(res.status === "error" ? res.message : res.message);
      }
    } catch (err) {
      setMessage(err instanceof Error ? err.message : "Reindex failed");
    } finally {
      setReindexing(false);
    }
  }

  if (hidden) return null;

  function openContract(id: string, name: string) {
    if (onOpenContract) {
      onOpenContract(id);
      return;
    }
  }

  return (
    <div className="space-y-4">
      <div>
        <h3 className="text-sm font-semibold text-slate-200">{title}</h3>
        <p className="text-xs text-slate-500 mt-1 leading-relaxed">{intro}</p>
      </div>

      {loading && (
        <p className="text-sm text-slate-500">Loading similarity…</p>
      )}

      {upgrade && (
        <p className="text-sm text-amber-300 bg-amber-900/20 border border-amber-800/40 rounded-lg p-3">
          {upgrade}{" "}
          <Link href="/pricing" className="text-amber-200 underline hover:text-white">
            View plans
          </Link>
        </p>
      )}

      {message && !loading && (
        <p className="text-sm text-slate-400 bg-[#111827] border border-[#1f2937] rounded-lg p-3">
          {message}
        </p>
      )}

      {notIndexed && !loading && (
        <div className="text-sm text-slate-400 bg-[#111827] border border-[#1f2937] rounded-lg p-3 space-y-2">
          <p>
            This contract is not in the search index yet. After the next stable promote it may index
            automatically; you can also rebuild the org index now.
          </p>
          <button
            type="button"
            onClick={() => void onReindex()}
            disabled={reindexing}
            className="px-3 py-1.5 text-xs bg-indigo-600 hover:bg-indigo-500 disabled:opacity-50 text-white rounded-lg"
          >
            {reindexing ? "Indexing…" : "Rebuild search index"}
          </button>
        </div>
      )}

      {!loading && !upgrade && !notIndexed && related.length > 0 && (
        <section className="space-y-2">
          <h4 className="text-xs font-medium text-slate-400 uppercase tracking-wider">
            Similar
          </h4>
          <ul className="space-y-1">
            {related.map((r) => (
              <li key={r.contract_id}>
                <button
                  type="button"
                  onClick={() => openContract(r.contract_id, r.name)}
                  className="w-full text-left px-3 py-2 rounded-lg bg-[#111827] border border-[#1f2937] hover:border-indigo-700/50 transition-colors"
                >
                  <span className="text-sm text-slate-200">{r.name}</span>
                  <span className="text-xs text-slate-500 ml-2 font-mono">
                    {pct(r.similarity)}
                    {r.latest_stable_version ? ` · v${r.latest_stable_version}` : ""}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}

      {!loading && !upgrade && duplicates.length > 0 && (
        <section className="space-y-2">
          <h4 className="text-xs font-medium text-amber-400 uppercase tracking-wider">
            Likely duplicates
          </h4>
          <ul className="space-y-2">
            {duplicates.map((d) => (
              <li
                key={d.contract_id}
                className="text-xs text-slate-400 bg-amber-900/10 border border-amber-900/30 rounded-lg p-3"
              >
                <button
                  type="button"
                  className="text-slate-200 font-medium hover:text-amber-200"
                  onClick={() => openContract(d.contract_id, d.name)}
                >
                  {d.name}
                </button>
                <span className="text-slate-500 ml-2 font-mono">{pct(d.similarity)}</span>
                <p className="mt-1 text-slate-500">{d.reason}</p>
              </li>
            ))}
          </ul>
        </section>
      )}

      {!loading && !upgrade && conflicts.length > 0 && (
        <section className="space-y-2">
          <h4 className="text-xs font-medium text-red-400 uppercase tracking-wider">
            Likely conflicts
          </h4>
          <ul className="space-y-2">
            {conflicts.map((c) => (
              <li
                key={c.contract_id}
                className="text-xs text-slate-400 bg-red-900/10 border border-red-900/30 rounded-lg p-3"
              >
                <button
                  type="button"
                  className="text-slate-200 font-medium hover:text-red-200"
                  onClick={() => openContract(c.contract_id, c.name)}
                >
                  {c.name}
                </button>
                <span className="text-slate-500 ml-2 font-mono">{pct(c.similarity)}</span>
                <p className="mt-1 text-slate-500">{c.reason}</p>
                {c.conflicts.length > 0 && (
                  <ul className="mt-1 list-disc list-inside text-slate-600">
                    {c.conflicts.slice(0, 4).map((line) => (
                      <li key={line}>{line}</li>
                    ))}
                  </ul>
                )}
              </li>
            ))}
          </ul>
        </section>
      )}

      {!loading && !upgrade && !notIndexed && !message &&
        related.length === 0 && duplicates.length === 0 && conflicts.length === 0 && (
        <p className="text-sm text-slate-500">No similar contracts in the index yet.</p>
      )}
    </div>
  );
}