const FENCE = "```";

// Plain string checks instead of a regex: AI output is untrusted, and a
// lazy-match regex fence-stripper backtracks polynomially on input like a
// fence followed by many spaces (CodeQL js/polynomial-redos). Mirrors
// sdks/python/src/contractgate/llm.py _strip_fence.
function stripFence(value) {
  const s = value.trim();
  if (s.length < 2 * FENCE.length || !s.startsWith(FENCE) || !s.endsWith(FENCE)) {
    return s;
  }
  let inner = s.slice(FENCE.length, -FENCE.length);
  if (inner.slice(0, 4).toLowerCase() === "json") inner = inner.slice(4);
  return inner.trim();
}

// Returns { parsed, error }. error is a short, human message that never
// echoes more than a 40-char prefix of the AI's output.
function parseAiOutput(value) {
  if (Array.isArray(value)) {
    return { parsed: null, error: "AI output is a JSON array, not one JSON object." };
  }
  if (value && typeof value === "object") {
    return { parsed: value, error: null };
  }
  if (typeof value !== "string") {
    return { parsed: null, error: "AI output must be one JSON object." };
  }
  const text = value.trim();
  if (!text) {
    return { parsed: null, error: "AI output is empty." };
  }
  if (text === "[object Object]") {
    return {
      parsed: null,
      error:
        "Zapier passed the AI output as [object Object]. Map the AI step's raw text output, not a pre-parsed field.",
    };
  }
  const stripped = stripFence(text);
  let parsed;
  try {
    parsed = JSON.parse(stripped);
  } catch {
    const start = stripped.length > 40 ? `${stripped.slice(0, 40)}…` : stripped;
    return { parsed: null, error: `AI output is not valid JSON (it starts "${start}").` };
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { parsed: null, error: "AI output must be one JSON object, not an array or a bare value." };
  }
  return { parsed, error: null };
}

module.exports = { stripFence, parseAiOutput };
