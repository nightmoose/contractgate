"use client";

/**
 * NewContractWizard — RFC-036 + RFC-037
 *
 * Source-first new contract creation modal.
 * Four paths:
 *   catalog  → fork a curated open-data contract
 *   csv      → infer a contract from CSV content
 *   api      → infer a contract from a live HTTP endpoint (RFC-037)
 *   blank    → raw YAML editor (existing ManualCreatePanel behaviour)
 */

import { useState, useEffect, useRef } from "react";
import { mutate } from "swr";
import clsx from "clsx";
import {
  listOpenDataContracts,
  forkPublicContract,
  inferCsv,
  inferUrl,
  inferJsonSchema,
  createContract,
  deployContract,
  type OpenDataContract,
} from "@/lib/api";
import { EXAMPLE_YAML } from "./examples";
import { SimilarContractsList } from "@/components/contracts/SimilarContractsList";
import {
  fetchSearchSuggest,
  suggestShowsNeighbors,
  type SuggestNeighbor,
} from "@/lib/contract-search";
import { csvRowsToSamples, samplesFromYamlSketch } from "@/lib/contract-search-samples";

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

type WizardStep = "pick" | "catalog" | "csv" | "api" | "jsonSchema" | "blank";

interface Props {
  onClose: () => void;
  onCreated: () => void;
  onOpenContract?: (contractId: string) => void;
}

// ---------------------------------------------------------------------------
// Source tile
// ---------------------------------------------------------------------------

function SourceTile({
  icon,
  title,
  description,
  onClick,
}: {
  icon: string;
  title: string;
  description: string;
  onClick: () => void;
}) {
  return (
    <button
      onClick={onClick}
      className="group flex flex-col items-start gap-3 p-5 bg-[#111827] hover:bg-[#1a2333] border border-[#1f2937] hover:border-indigo-700/60 rounded-xl text-left transition-all focus:outline-none focus:border-indigo-500"
    >
      <span className="text-3xl">{icon}</span>
      <div>
        <p className="text-sm font-semibold text-slate-100 group-hover:text-white">
          {title}
        </p>
        <p className="text-xs text-slate-500 mt-1 leading-relaxed">{description}</p>
      </div>
    </button>
  );
}

// ---------------------------------------------------------------------------
// Step: pick source
// ---------------------------------------------------------------------------

function PickStep({ onPick }: { onPick: (step: WizardStep) => void }) {
  return (
    <div className="space-y-5">
      <div>
        <h3 className="text-base font-semibold text-slate-100">How do you want to start?</h3>
        <p className="text-sm text-slate-500 mt-1">
          Choose a source for your contract. You can customise everything after creation.
        </p>
      </div>
      <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-5 gap-4">
        <SourceTile
          icon="🗂"
          title="Fork from Catalog"
          description="Pick a curated open-data source (census, transit, etc.) and fork it into your org."
          onClick={() => onPick("catalog")}
        />
        <SourceTile
          icon="📊"
          title="Infer from CSV"
          description="Upload or paste a CSV. Field types, enums, and patterns are inferred automatically."
          onClick={() => onPick("csv")}
        />
        <SourceTile
          icon="🔌"
          title="Connect an API"
          description="Paste an endpoint URL. DataContractGate fetches a sample and infers the schema."
          onClick={() => onPick("api")}
        />
        <SourceTile
          icon="🧩"
          title="Paste JSON Schema"
          description="Paste a JSON Schema (OpenAI, Anthropic tool, or Pydantic). Preview the converted contract and warnings before deploying."
          onClick={() => onPick("jsonSchema")}
        />
        <SourceTile
          icon="✏️"
          title="Start Blank"
          description="Open a YAML editor pre-filled with an example contract. Full control from day one."
          onClick={() => onPick("blank")}
        />
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Step: fork from catalog
// ---------------------------------------------------------------------------

function CatalogStep({ onCreated, onBack }: { onCreated: () => void; onBack: () => void }) {
  const [contracts, setContracts] = useState<OpenDataContract[] | null>(null);
  const [loadErr, setLoadErr] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<OpenDataContract | null>(null);
  const [forkName, setForkName] = useState("");
  const [forking, setForking] = useState(false);
  const [forkErr, setForkErr] = useState<string | null>(null);

  useEffect(() => {
    listOpenDataContracts()
      .then(setContracts)
      .catch((e) => setLoadErr(e instanceof Error ? e.message : String(e)));
  }, []);

  const filtered = contracts?.filter((c) =>
    c.name.toLowerCase().includes(query.toLowerCase()) ||
    (c.description ?? "").toLowerCase().includes(query.toLowerCase())
  ) ?? [];

  const handleSelect = (c: OpenDataContract) => {
    setSelected(c);
    // Pre-fill fork name from the catalog contract name
    setForkName(c.name);
    setForkErr(null);
  };

  const handleFork = async () => {
    if (!selected || !forkName.trim()) return;
    setForking(true);
    setForkErr(null);
    try {
      await forkPublicContract(selected.id, { name: forkName.trim() });
      await mutate("contracts");
      onCreated();
    } catch (e: unknown) {
      setForkErr(e instanceof Error ? e.message : String(e));
    } finally {
      setForking(false);
    }
  };

  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3">
        <button
          onClick={onBack}
          className="text-slate-500 hover:text-slate-300 text-sm transition-colors"
        >
          ← Back
        </button>
        <h3 className="text-base font-semibold text-slate-100">Fork from Catalog</h3>
      </div>

      {loadErr && (
        <p className="text-sm text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2">
          {loadErr}
        </p>
      )}

      {!contracts && !loadErr && (
        <p className="text-sm text-slate-500">Loading catalog…</p>
      )}

      {contracts && contracts.length === 0 && (
        <div className="flex flex-col items-center justify-center h-40 text-slate-600">
          <p className="text-4xl mb-3">🗂</p>
          <p className="text-sm">No curated contracts in the catalog yet.</p>
        </div>
      )}

      {contracts && contracts.length > 0 && (
        <>
          {/* Search */}
          <div className="relative">
            <span className="absolute left-3 top-1/2 -translate-y-1/2 text-slate-500 text-sm pointer-events-none">
              🔍
            </span>
            <input
              type="text"
              placeholder="Filter contracts…"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              className="w-full pl-8 pr-4 py-2 bg-[#0a0d12] border border-[#1f2937] rounded-lg text-sm text-slate-200 placeholder-slate-600 outline-none focus:border-indigo-600 transition-colors"
            />
          </div>

          {/* Contract list */}
          <div className="space-y-2 max-h-56 overflow-y-auto pr-1">
            {filtered.length === 0 ? (
              <p className="text-sm text-slate-500 py-4 text-center">No matches.</p>
            ) : (
              filtered.map((c) => (
                <button
                  key={c.id}
                  onClick={() => handleSelect(c)}
                  className={clsx(
                    "w-full text-left p-4 rounded-lg border transition-all",
                    selected?.id === c.id
                      ? "bg-indigo-900/20 border-indigo-700/60 text-slate-100"
                      : "bg-[#111827] border-[#1f2937] hover:border-[#374151] text-slate-300"
                  )}
                >
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="text-sm font-medium">{c.name}</span>
                    <span className="text-[10px] px-1.5 py-0.5 rounded-full bg-slate-700 text-slate-400 uppercase tracking-wider font-mono">
                      {c.source_format} · v{c.version}
                    </span>
                  </div>
                  {c.description && (
                    <p className="text-xs text-slate-500 mt-1 leading-relaxed line-clamp-2">
                      {c.description}
                    </p>
                  )}
                </button>
              ))
            )}
          </div>

          {/* Fork name + action */}
          {selected && (
            <div className="pt-2 border-t border-[#1f2937] space-y-3">
              <div>
                <label className="text-xs font-medium text-slate-400 uppercase tracking-wider mb-1.5 block">
                  Fork Name
                </label>
                <input
                  type="text"
                  value={forkName}
                  onChange={(e) => setForkName(e.target.value)}
                  placeholder="my_contract_name"
                  className="w-full bg-[#0a0d12] border border-[#1f2937] rounded-lg px-3 py-2 text-sm text-slate-200 font-mono placeholder-slate-600 outline-none focus:border-indigo-600 transition-colors"
                />
              </div>
              {forkErr && (
                <p className="text-xs text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2">
                  {forkErr}
                </p>
              )}
              <button
                onClick={handleFork}
                disabled={forking || !forkName.trim()}
                className="px-4 py-2 bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 disabled:cursor-not-allowed text-white text-sm font-medium rounded-lg transition-colors"
              >
                {forking ? "Forking…" : "Fork into my contracts →"}
              </button>
            </div>
          )}
        </>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Step: infer from CSV
// ---------------------------------------------------------------------------

type CsvInputMode = "paste" | "upload";

function CsvStep({
  onCreated,
  onBack,
  onOpenContract,
}: {
  onCreated: () => void;
  onBack: () => void;
  onOpenContract?: (contractId: string) => void;
}) {
  const [inputMode, setInputMode] = useState<CsvInputMode>("paste");
  const [csvText, setCsvText] = useState("");
  const [fileName, setFileName] = useState<string | null>(null);
  const [contractName, setContractName] = useState("my_contract");
  const [generatedYaml, setGeneratedYaml] = useState<string | null>(null);
  const [fieldCount, setFieldCount] = useState<number | null>(null);
  const [rowCount, setRowCount] = useState<number | null>(null);
  const [inferring, setInferring] = useState(false);
  const [inferErr, setInferErr] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveErr, setSaveErr] = useState<string | null>(null);
  const [similarNeighbors, setSimilarNeighbors] = useState<SuggestNeighbor[]>([]);

  const handleFileChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    setFileName(file.name);
    const base = file.name.replace(/\.[^.]+$/, "").replace(/[^a-zA-Z0-9_]/g, "_").toLowerCase();
    if (base) setContractName(base);
    const reader = new FileReader();
    reader.onload = (ev) => {
      setCsvText(ev.target?.result as string ?? "");
      setGeneratedYaml(null);
      setInferErr(null);
    };
    reader.readAsText(file);
  };

  const handleInfer = async () => {
    const content = csvText.trim();
    if (!content) { setInferErr("Paste or upload a CSV first."); return; }
    setInferring(true); setInferErr(null); setGeneratedYaml(null);
    setSimilarNeighbors([]);
    try {
      const res = await inferCsv({ name: contractName, csv_content: content });
      setGeneratedYaml(res.yaml_content);
      setFieldCount(res.field_count);
      setRowCount(res.sample_count);
      const samples = csvRowsToSamples(content);
      if (samples.length > 0) {
        const suggested = await fetchSearchSuggest({ name: contractName, samples });
        if (suggested.status === "ok" && suggestShowsNeighbors(suggested.data)) {
          setSimilarNeighbors(suggested.data.nearest);
        }
      }
    } catch (e: unknown) {
      setInferErr(e instanceof Error ? e.message : String(e));
    } finally { setInferring(false); }
  };

  const handleSave = async () => {
    if (!generatedYaml) return;
    setSaving(true); setSaveErr(null);
    try {
      await createContract(generatedYaml);
      await mutate("contracts");
      onCreated();
    } catch (e: unknown) {
      setSaveErr(e instanceof Error ? e.message : String(e));
    } finally { setSaving(false); }
  };

  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3">
        <button
          onClick={onBack}
          className="text-slate-500 hover:text-slate-300 text-sm transition-colors"
        >
          ← Back
        </button>
        <h3 className="text-base font-semibold text-slate-100">Infer from CSV</h3>
      </div>

      {/* Input mode toggle */}
      <div className="flex gap-1 bg-[#0a0d12] border border-[#1f2937] rounded-lg p-1 w-fit">
        {(["paste", "upload"] as CsvInputMode[]).map((m) => (
          <button
            key={m}
            onClick={() => { setInputMode(m); setGeneratedYaml(null); setInferErr(null); }}
            className={clsx(
              "px-4 py-1.5 text-sm font-medium rounded-md transition-colors",
              inputMode === m ? "bg-[#1f2937] text-slate-100" : "text-slate-500 hover:text-slate-300"
            )}
          >
            {m === "paste" ? "📋 Paste" : "📁 Upload"}
          </button>
        ))}
      </div>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        {/* CSV input */}
        <div>
          {inputMode === "paste" ? (
            <textarea
              className="w-full h-52 bg-[#0a0d12] text-orange-300 font-mono text-sm p-4 rounded-lg border border-[#1f2937] outline-none focus:border-orange-700 resize-y"
              value={csvText}
              onChange={(e) => { setCsvText(e.target.value); setGeneratedYaml(null); setInferErr(null); }}
              spellCheck={false}
              placeholder={"id,name,amount,created_at\n1,Alice,99.99,2024-01-01"}
            />
          ) : (
            <div className="flex flex-col items-center justify-center h-52 border-2 border-dashed border-[#2d3748] rounded-lg bg-[#0a0d12] gap-3">
              <span className="text-3xl">📊</span>
              <p className="text-sm text-slate-400">
                {fileName ? <span className="text-orange-400 font-mono">{fileName}</span> : "Select a CSV file"}
              </p>
              {csvText && <p className="text-xs text-slate-500">{csvText.split("\n").length} lines loaded</p>}
              <label className="px-4 py-2 bg-[#1f2937] hover:bg-[#374151] text-slate-300 text-sm font-medium rounded-lg cursor-pointer transition-colors">
                Browse…
                <input
                  type="file"
                  accept=".csv,.tsv,.txt"
                  className="hidden"
                  onChange={handleFileChange}
                />
              </label>
            </div>
          )}
          {inferErr && (
            <p className="mt-2 text-xs text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2">{inferErr}</p>
          )}
        </div>

        {/* Generated YAML */}
        <div>
          <div className="flex items-center justify-between mb-1.5">
            <label className="text-xs font-medium text-slate-400 uppercase tracking-wider">
              Generated YAML
            </label>
            {generatedYaml && fieldCount !== null && (
              <span className="text-xs text-green-500">
                ✔ {fieldCount} field{fieldCount !== 1 ? "s" : ""} · {rowCount} row{rowCount !== 1 ? "s" : ""}
              </span>
            )}
          </div>
          <textarea
            className={clsx(
              "w-full h-52 font-mono text-sm p-4 rounded-lg border outline-none resize-y transition-colors",
              generatedYaml
                ? "bg-[#0a0d12] text-green-300 border-[#1f2937] focus:border-green-700"
                : "bg-[#0a0d12]/50 text-slate-600 border-[#1f2937]/50 cursor-not-allowed"
            )}
            value={generatedYaml ?? "// Infer a contract to see YAML here…"}
            onChange={(e) => setGeneratedYaml(e.target.value)}
            spellCheck={false}
            readOnly={!generatedYaml}
          />
          {saveErr && (
            <p className="mt-2 text-xs text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2">{saveErr}</p>
          )}
          {similarNeighbors.length > 0 && (
            <div className="mt-2">
              <SimilarContractsList
                neighbors={similarNeighbors}
                onOpenContract={onOpenContract}
              />
            </div>
          )}
        </div>
      </div>

      {/* Controls */}
      <div className="flex items-center gap-3 flex-wrap pt-1">
        <div className="flex items-center gap-2">
          <label className="text-xs text-slate-400 whitespace-nowrap">Contract name</label>
          <input
            type="text"
            value={contractName}
            onChange={(e) => setContractName(e.target.value)}
            className="bg-[#0a0d12] border border-[#1f2937] rounded-lg px-3 py-1.5 text-sm text-slate-200 outline-none focus:border-orange-700 w-44"
            placeholder="my_contract"
          />
        </div>
        <button
          onClick={handleInfer}
          disabled={inferring || !csvText.trim()}
          className="px-4 py-2 bg-orange-600 hover:bg-orange-500 disabled:opacity-40 text-white text-sm font-medium rounded-lg transition-colors"
        >
          {inferring ? "Inferring…" : "✦ Infer from CSV"}
        </button>
        {generatedYaml && (
          <button
            onClick={handleSave}
            disabled={saving}
            className="px-4 py-2 bg-green-600 hover:bg-green-500 disabled:opacity-50 text-white text-sm font-medium rounded-lg transition-colors"
          >
            {saving ? "Saving…" : "Save Contract"}
          </button>
        )}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Step: connect an API (RFC-037)
// ---------------------------------------------------------------------------

interface HeaderRow { key: string; value: string }

function ApiStep({
  onCreated,
  onBack,
  onOpenContract,
}: {
  onCreated: () => void;
  onBack: () => void;
  onOpenContract?: (contractId: string) => void;
}) {
  const [url, setUrl] = useState("");
  const [contractName, setContractName] = useState("my_api_contract");
  const [headers, setHeaders] = useState<HeaderRow[]>([]);
  const [showHeaders, setShowHeaders] = useState(false);
  const [generatedYaml, setGeneratedYaml] = useState<string | null>(null);
  const [detectedFormat, setDetectedFormat] = useState<string | null>(null);
  const [fieldCount, setFieldCount] = useState<number | null>(null);
  const [rowCount, setRowCount] = useState<number | null>(null);
  const [fetching, setFetching] = useState(false);
  const [fetchErr, setFetchErr] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveErr, setSaveErr] = useState<string | null>(null);
  const [similarNeighbors, setSimilarNeighbors] = useState<SuggestNeighbor[]>([]);

  const addHeader = () => setHeaders((h) => [...h, { key: "", value: "" }]);
  const removeHeader = (i: number) => setHeaders((h) => h.filter((_, idx) => idx !== i));
  const updateHeader = (i: number, field: "key" | "value", val: string) =>
    setHeaders((h) => h.map((row, idx) => (idx === i ? { ...row, [field]: val } : row)));

  const handleFetch = async () => {
    if (!url.trim()) { setFetchErr("URL is required."); return; }
    setFetching(true); setFetchErr(null); setGeneratedYaml(null);
    setSimilarNeighbors([]);
    const hdrs: Record<string, string> = {};
    for (const { key, value } of headers) {
      if (key.trim()) hdrs[key.trim()] = value;
    }
    try {
      const res = await inferUrl({
        name: contractName,
        url: url.trim(),
        ...(Object.keys(hdrs).length > 0 ? { headers: hdrs } : {}),
      });
      setGeneratedYaml(res.yaml_content);
      setDetectedFormat(res.detected_format);
      setFieldCount(res.field_count);
      setRowCount(res.sample_count);
      const samples = samplesFromYamlSketch(res.yaml_content);
      if (samples.length > 0) {
        const suggested = await fetchSearchSuggest({ name: contractName, samples });
        if (suggested.status === "ok" && suggestShowsNeighbors(suggested.data)) {
          setSimilarNeighbors(suggested.data.nearest);
        }
      }
    } catch (e: unknown) {
      setFetchErr(e instanceof Error ? e.message : String(e));
    } finally { setFetching(false); }
  };

  const handleSave = async () => {
    if (!generatedYaml) return;
    setSaving(true); setSaveErr(null);
    try {
      await createContract(generatedYaml);
      await mutate("contracts");
      onCreated();
    } catch (e: unknown) {
      setSaveErr(e instanceof Error ? e.message : String(e));
    } finally { setSaving(false); }
  };

  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3">
        <button onClick={onBack} className="text-slate-500 hover:text-slate-300 text-sm transition-colors">
          ← Back
        </button>
        <h3 className="text-base font-semibold text-slate-100">Connect an API</h3>
      </div>

      {/* URL + name row */}
      <div className="space-y-3">
        <div>
          <label className="text-xs font-medium text-slate-400 uppercase tracking-wider mb-1.5 block">
            Endpoint URL
          </label>
          <input
            type="url"
            value={url}
            onChange={(e) => { setUrl(e.target.value); setGeneratedYaml(null); setFetchErr(null); }}
            placeholder="https://api.example.com/v1/events"
            className="w-full bg-[#0a0d12] border border-[#1f2937] rounded-lg px-3 py-2 text-sm text-slate-200 font-mono placeholder-slate-600 outline-none focus:border-indigo-600 transition-colors"
          />
        </div>

        <div className="flex items-center gap-3 flex-wrap">
          <div className="flex items-center gap-2">
            <label className="text-xs text-slate-400 whitespace-nowrap">Contract name</label>
            <input
              type="text"
              value={contractName}
              onChange={(e) => setContractName(e.target.value)}
              className="bg-[#0a0d12] border border-[#1f2937] rounded-lg px-3 py-1.5 text-sm text-slate-200 outline-none focus:border-indigo-600 w-44"
              placeholder="my_api_contract"
            />
          </div>
          <button
            onClick={() => setShowHeaders((v) => !v)}
            className="text-xs text-slate-500 hover:text-slate-300 transition-colors underline underline-offset-2"
          >
            {showHeaders ? "Hide headers" : "Add headers"}
          </button>
        </div>

        {/* Optional headers */}
        {showHeaders && (
          <div className="space-y-2">
            <p className="text-xs text-slate-500">
              Custom request headers (e.g. <code className="text-slate-400">Authorization: Bearer tok_xxx</code>)
            </p>
            {headers.map((row, i) => (
              <div key={i} className="flex items-center gap-2">
                <input
                  type="text"
                  value={row.key}
                  onChange={(e) => updateHeader(i, "key", e.target.value)}
                  placeholder="Header-Name"
                  className="flex-1 bg-[#0a0d12] border border-[#1f2937] rounded-lg px-3 py-1.5 text-xs text-slate-200 font-mono outline-none focus:border-indigo-600"
                />
                <input
                  type="text"
                  value={row.value}
                  onChange={(e) => updateHeader(i, "value", e.target.value)}
                  placeholder="value"
                  className="flex-1 bg-[#0a0d12] border border-[#1f2937] rounded-lg px-3 py-1.5 text-xs text-slate-200 font-mono outline-none focus:border-indigo-600"
                />
                <button
                  onClick={() => removeHeader(i)}
                  className="text-slate-600 hover:text-red-400 text-sm transition-colors px-1"
                  aria-label="Remove header"
                >
                  ✕
                </button>
              </div>
            ))}
            <button
              onClick={addHeader}
              className="text-xs text-indigo-400 hover:text-indigo-300 transition-colors"
            >
              + Add header
            </button>
          </div>
        )}
      </div>

      {fetchErr && (
        <p className="text-xs text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2">{fetchErr}</p>
      )}

      {/* Generated YAML */}
      {generatedYaml !== null && (
        <div>
          <div className="flex items-center justify-between mb-1.5">
            <label className="text-xs font-medium text-slate-400 uppercase tracking-wider">
              Generated YAML
            </label>
            {fieldCount !== null && (
              <span className="text-xs text-green-500">
                ✔ {detectedFormat?.toUpperCase()} · {fieldCount} field{fieldCount !== 1 ? "s" : ""} · {rowCount} row{rowCount !== 1 ? "s" : ""}
              </span>
            )}
          </div>
          <textarea
            className="w-full h-64 bg-[#0a0d12] text-green-300 font-mono text-sm p-4 rounded-lg border border-[#1f2937] outline-none focus:border-green-700 resize-y"
            value={generatedYaml}
            onChange={(e) => setGeneratedYaml(e.target.value)}
            spellCheck={false}
          />
          {saveErr && (
            <p className="mt-2 text-xs text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2">{saveErr}</p>
          )}
          {similarNeighbors.length > 0 && (
            <div className="mt-2">
              <SimilarContractsList
                neighbors={similarNeighbors}
                onOpenContract={onOpenContract}
              />
            </div>
          )}
        </div>
      )}

      {/* Actions */}
      <div className="flex items-center gap-3 flex-wrap">
        <button
          onClick={handleFetch}
          disabled={fetching || !url.trim()}
          className="px-4 py-2 bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 disabled:cursor-not-allowed text-white text-sm font-medium rounded-lg transition-colors"
        >
          {fetching ? "Fetching…" : "🔌 Fetch & Infer"}
        </button>
        {generatedYaml && (
          <button
            onClick={handleSave}
            disabled={saving}
            className="px-4 py-2 bg-green-600 hover:bg-green-500 disabled:opacity-50 text-white text-sm font-medium rounded-lg transition-colors"
          >
            {saving ? "Saving…" : "Save Contract"}
          </button>
        )}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Step: paste JSON Schema
// ---------------------------------------------------------------------------

function JsonSchemaStep({
  onCreated,
  onBack,
  onOpenContract,
}: {
  onCreated: () => void;
  onBack: () => void;
  onOpenContract?: (contractId: string) => void;
}) {
  const [schemaText, setSchemaText] = useState("");
  const [contractName, setContractName] = useState("my_contract");
  const [previewYaml, setPreviewYaml] = useState<string | null>(null);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [previewing, setPreviewing] = useState(false);
  const [previewErr, setPreviewErr] = useState<string | null>(null);
  const [deploying, setDeploying] = useState(false);
  const [deployErr, setDeployErr] = useState<string | null>(null);
  const [deployedId, setDeployedId] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveErr, setSaveErr] = useState<string | null>(null);

  const parseSchema = (): Record<string, unknown> | null => {
    try {
      return JSON.parse(schemaText);
    } catch {
      setPreviewErr("Paste valid JSON: could not parse the schema.");
      return null;
    }
  };

  const handlePreview = async () => {
    if (!schemaText.trim()) {
      setPreviewErr("Paste a JSON Schema first.");
      return;
    }
    const schema = parseSchema();
    if (!schema) return;
    setPreviewing(true);
    setPreviewErr(null);
    setDeployErr(null);
    setDeployedId(null);
    try {
      const res = await inferJsonSchema({ json_schema: schema, name: contractName || undefined });
      setPreviewYaml(res.yaml_content);
      setWarnings(res.warnings ?? []);
    } catch (e: unknown) {
      setPreviewErr(e instanceof Error ? e.message : String(e));
      setPreviewYaml(null);
    } finally {
      setPreviewing(false);
    }
  };

  const handleDeploy = async () => {
    if (!contractName.trim()) {
      setDeployErr("Contract name is required to deploy.");
      return;
    }
    const schema = parseSchema();
    if (!schema) return;
    setDeploying(true);
    setDeployErr(null);
    try {
      const res = await deployContract({ name: contractName.trim(), json_schema: schema });
      setDeployedId(res.contract_id);
      await mutate("contracts");
      onCreated();
      onOpenContract?.(res.contract_id);
    } catch (e: unknown) {
      setDeployErr(e instanceof Error ? e.message : String(e));
    } finally {
      setDeploying(false);
    }
  };

  const handleSaveDraft = async () => {
    if (!previewYaml) return;
    setSaving(true);
    setSaveErr(null);
    try {
      await createContract(previewYaml);
      await mutate("contracts");
      onCreated();
    } catch (e: unknown) {
      setSaveErr(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3">
        <button
          onClick={onBack}
          className="text-slate-500 hover:text-slate-300 text-sm transition-colors"
        >
          ← Back
        </button>
        <h3 className="text-base font-semibold text-slate-100">Paste JSON Schema</h3>
      </div>
      <p className="text-xs text-slate-500">
        Paste a plain JSON Schema, an OpenAI <code className="text-slate-400">response_format</code>/
        Responses <code className="text-slate-400">text.format</code>, or an Anthropic tool{" "}
        <code className="text-slate-400">input_schema</code>. A deliberately bounded subset is
        supported. Unsupported constructs are rejected with the exact JSON Pointer to fix.
      </p>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        {/* Schema input */}
        <div>
          <div className="flex items-center gap-2 mb-1.5">
            <label className="text-xs text-slate-400 whitespace-nowrap">Contract name</label>
            <input
              type="text"
              value={contractName}
              onChange={(e) => setContractName(e.target.value)}
              className="bg-[#0a0d12] border border-[#1f2937] rounded-lg px-3 py-1.5 text-sm text-slate-200 outline-none focus:border-indigo-600 w-44"
              placeholder="my_contract"
            />
          </div>
          <textarea
            className="w-full h-64 bg-[#0a0d12] text-indigo-300 font-mono text-sm p-4 rounded-lg border border-[#1f2937] outline-none focus:border-indigo-700 resize-y"
            value={schemaText}
            onChange={(e) => {
              setSchemaText(e.target.value);
              setPreviewYaml(null);
              setPreviewErr(null);
            }}
            spellCheck={false}
            placeholder={'{\n  "type": "object",\n  "required": ["id"],\n  "properties": {\n    "id": { "type": "string" }\n  }\n}'}
          />
          {previewErr && (
            <p className="mt-2 text-xs text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2 whitespace-pre-wrap">
              {previewErr}
            </p>
          )}
        </div>

        {/* Preview */}
        <div>
          <div className="flex items-center justify-between mb-1.5">
            <label className="text-xs font-medium text-slate-400 uppercase tracking-wider">
              Converted Contract
            </label>
          </div>
          <textarea
            className={clsx(
              "w-full h-64 font-mono text-sm p-4 rounded-lg border outline-none resize-y transition-colors",
              previewYaml
                ? "bg-[#0a0d12] text-green-300 border-[#1f2937] focus:border-green-700"
                : "bg-[#0a0d12]/50 text-slate-600 border-[#1f2937]/50 cursor-not-allowed"
            )}
            value={previewYaml ?? "// Preview the schema to see the converted contract here…"}
            onChange={(e) => setPreviewYaml(e.target.value)}
            spellCheck={false}
            readOnly={!previewYaml}
          />
          {warnings.length > 0 && (
            <div className="mt-2 text-xs text-amber-400 bg-amber-900/10 border border-amber-800/40 rounded p-2 space-y-1">
              {warnings.map((w, i) => (
                <p key={i}>⚠ {w}</p>
              ))}
            </div>
          )}
          {deployErr && (
            <p className="mt-2 text-xs text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2 whitespace-pre-wrap">
              {deployErr}
            </p>
          )}
          {saveErr && (
            <p className="mt-2 text-xs text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2">{saveErr}</p>
          )}
          {deployedId && (
            <p className="mt-2 text-xs text-green-500">✔ Deployed as a stable version. Opening it now.</p>
          )}
        </div>
      </div>

      {/* Actions */}
      <div className="flex items-center gap-3 flex-wrap pt-1">
        <button
          onClick={handlePreview}
          disabled={previewing || !schemaText.trim()}
          className="px-4 py-2 bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 disabled:cursor-not-allowed text-white text-sm font-medium rounded-lg transition-colors"
        >
          {previewing ? "Converting…" : "🧩 Preview Contract"}
        </button>
        {previewYaml && (
          <>
            <button
              onClick={handleDeploy}
              disabled={deploying}
              className="px-4 py-2 bg-green-600 hover:bg-green-500 disabled:opacity-50 text-white text-sm font-medium rounded-lg transition-colors"
            >
              {deploying ? "Deploying…" : "Deploy and test"}
            </button>
            <button
              onClick={handleSaveDraft}
              disabled={saving}
              className="px-4 py-2 bg-[#1f2937] hover:bg-[#374151] disabled:opacity-50 text-slate-200 text-sm font-medium rounded-lg transition-colors"
            >
              {saving ? "Saving…" : "Save as draft"}
            </button>
          </>
        )}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Step: start blank
// ---------------------------------------------------------------------------

function BlankStep({ onCreated, onBack }: { onCreated: () => void; onBack: () => void }) {
  const [yaml, setYaml] = useState(EXAMPLE_YAML);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleCreate = async () => {
    setCreating(true); setError(null);
    try {
      await createContract(yaml);
      await mutate("contracts");
      onCreated();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally { setCreating(false); }
  };

  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3">
        <button
          onClick={onBack}
          className="text-slate-500 hover:text-slate-300 text-sm transition-colors"
        >
          ← Back
        </button>
        <h3 className="text-base font-semibold text-slate-100">New Contract (YAML)</h3>
      </div>

      <textarea
        className="w-full h-80 bg-[#0a0d12] text-green-300 font-mono text-sm p-4 rounded-lg border border-[#1f2937] outline-none focus:border-green-700 resize-y"
        value={yaml}
        onChange={(e) => setYaml(e.target.value)}
        spellCheck={false}
      />

      {error && (
        <p className="text-sm text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2">{error}</p>
      )}

      <div className="flex gap-3">
        <button
          onClick={handleCreate}
          disabled={creating}
          className="px-4 py-2 bg-green-600 hover:bg-green-500 disabled:opacity-50 text-white text-sm font-medium rounded-lg transition-colors"
        >
          {creating ? "Creating…" : "Create Contract"}
        </button>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Wizard shell
// ---------------------------------------------------------------------------

export function NewContractWizard({ onClose, onCreated, onOpenContract }: Props) {
  const [step, setStep] = useState<WizardStep>("pick");
  const overlayRef = useRef<HTMLDivElement>(null);

  // Close on Escape
  useEffect(() => {
    const handler = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [onClose]);

  const handleCreated = () => {
    onCreated();
  };

  return (
    <div
      ref={overlayRef}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4"
      onClick={(e) => { if (e.target === overlayRef.current) onClose(); }}
    >
      <div className="bg-[#0f1623] border border-[#1f2937] rounded-2xl w-full max-w-3xl shadow-2xl flex flex-col max-h-[90vh]">
        {/* Header */}
        <div className="flex items-center justify-between px-6 py-5 border-b border-[#1f2937]">
          <div>
            <h2 className="text-lg font-semibold text-slate-100">New Contract</h2>
            {step !== "pick" && (
              <p className="text-xs text-slate-500 mt-0.5">
                {step === "catalog" && "Fork a curated open-data source"}
                {step === "csv" && "Infer contract from CSV"}
                {step === "api" && "Infer contract from a live API endpoint"}
                {step === "jsonSchema" && "Convert a JSON Schema into a native contract"}
                {step === "blank" && "Write YAML from scratch"}
              </p>
            )}
          </div>
          <button
            onClick={onClose}
            className="text-slate-500 hover:text-slate-300 transition-colors text-xl leading-none ml-4"
            aria-label="Close"
          >
            ✕
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 overflow-auto p-6">
          {step === "pick" && <PickStep onPick={setStep} />}
          {step === "catalog" && (
            <CatalogStep onCreated={handleCreated} onBack={() => setStep("pick")} />
          )}
          {step === "csv" && (
            <CsvStep
              onCreated={handleCreated}
              onBack={() => setStep("pick")}
              onOpenContract={onOpenContract}
            />
          )}
          {step === "api" && (
            <ApiStep
              onCreated={handleCreated}
              onBack={() => setStep("pick")}
              onOpenContract={onOpenContract}
            />
          )}
          {step === "jsonSchema" && (
            <JsonSchemaStep
              onCreated={handleCreated}
              onBack={() => setStep("pick")}
              onOpenContract={onOpenContract}
            />
          )}
          {step === "blank" && (
            <BlankStep onCreated={handleCreated} onBack={() => setStep("pick")} />
          )}
        </div>

        {/* Footer hint */}
        <div className="px-6 py-3 border-t border-[#1f2937] flex items-center justify-end">
          <span className="text-xs text-slate-600">
            Press <kbd className="bg-[#1f2937] px-1 rounded">Esc</kbd> to close
          </span>
        </div>
      </div>
    </div>
  );
}
