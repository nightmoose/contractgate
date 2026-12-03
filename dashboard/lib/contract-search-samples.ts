import * as yaml from "js-yaml";

/** Parse a simple CSV body into JSON sample objects for search suggest. */
export function csvRowsToSamples(csvText: string, maxRows = 20): Record<string, string>[] {
  const lines = csvText.trim().split(/\r?\n/).filter((l) => l.trim());
  if (lines.length < 2) return [];
  const header = splitCsvLine(lines[0]);
  const out: Record<string, string>[] = [];
  for (let i = 1; i < lines.length && out.length < maxRows; i++) {
    const cells = splitCsvLine(lines[i]);
    const row: Record<string, string> = {};
    header.forEach((h, idx) => {
      if (h) row[h] = cells[idx] ?? "";
    });
    if (Object.keys(row).length > 0) out.push(row);
  }
  return out;
}

function splitCsvLine(line: string): string[] {
  const cells: string[] = [];
  let cur = "";
  let inQuotes = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (ch === '"') {
      if (inQuotes && line[i + 1] === '"') {
        cur += '"';
        i++;
      } else {
        inQuotes = !inQuotes;
      }
      continue;
    }
    if (ch === "," && !inQuotes) {
      cells.push(cur.trim());
      cur = "";
      continue;
    }
    cur += ch;
  }
  cells.push(cur.trim());
  return cells;
}

/** Build one placeholder sample from inferred YAML entity names (API infer path). */
export function samplesFromYamlSketch(yamlContent: string): Record<string, string>[] {
  try {
    const doc = yaml.load(yamlContent) as Record<string, unknown>;
    const entities = (
      doc?.ontology as { entities?: { name?: string }[] } | undefined
    )?.entities;
    if (!entities?.length) return [];
    const row: Record<string, string> = {};
    for (const e of entities) {
      if (typeof e?.name === "string" && e.name) row[e.name] = "";
    }
    return Object.keys(row).length > 0 ? [row] : [];
  } catch {
    return [];
  }
}