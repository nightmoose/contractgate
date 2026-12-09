/**
 * Incremental JSON parser and provider chunk adapters for streaming checks.
 *
 * Pure: no I/O. Character scanning only (no regex), so untrusted model text
 * cannot trigger polynomial backtracking (CodeQL js/polynomial-redos).
 *
 * Accumulated text is capped at 1 MiB. Past the cap `capped` is set and
 * further input is not parsed. Callers still forward every chunk.
 */

export const BYTE_CAP = 1_048_576;

export interface ParsedField {
  key: string;
  value: unknown;
  offset: number;
}

interface Frame {
  kind: 'object' | 'array';
  obj: Record<string, unknown> | unknown[];
  expect: 'key_or_end' | 'colon' | 'value' | 'comma_or_end';
  key?: string;
}

export class IncrementalJsonParser {
  text = '';
  byteLen = 0;
  capped = false;
  complete = false;
  fields: ParsedField[] = [];

  #i = 0;
  #start = -1;
  #end = -1;
  #phase: 'lead' | 'body' | 'trail' | 'dead' = 'lead';
  #stack: Frame[] = [];
  #scalar: 'string' | 'number' | 'literal' | null = null;
  #readingKey = false;
  #buf: string[] = [];
  #esc = 0;
  #hex = '';
  #high: number | null = null;

  feed(chunk: string): ParsedField[] {
    if (!chunk) return [];
    if (!this.capped) {
      const encoded = utf8Bytes(chunk);
      const room = BYTE_CAP - this.byteLen;
      if (room <= 0) {
        this.capped = true;
      } else if (encoded.length > room) {
        this.capped = true;
        const piece = utf8Prefix(encoded, room);
        if (piece) {
          this.text += piece;
          this.byteLen += utf8Bytes(piece).length;
        }
      } else {
        this.text += chunk;
        this.byteLen += encoded.length;
      }
    }
    const before = this.fields.length;
    this.#scan();
    return this.fields.slice(before);
  }

  jsonSlice(): string {
    if (this.#start < 0) return '';
    const end = this.#end >= 0 ? this.#end : this.text.length;
    return this.text.slice(this.#start, end);
  }

  partialObject(): Record<string, unknown> {
    if (this.complete) {
      try {
        const obj = JSON.parse(this.jsonSlice()) as unknown;
        if (obj !== null && typeof obj === 'object' && !Array.isArray(obj)) {
          return obj as Record<string, unknown>;
        }
      } catch {
        // Fall through to fields completed so far.
      }
    }
    const out: Record<string, unknown> = {};
    for (const field of this.fields) out[field.key] = field.value;
    return out;
  }

  #scan(): void {
    while (this.#i < this.text.length && this.#phase !== 'dead') {
      if (this.#phase === 'trail') {
        this.#i = this.text.length;
        return;
      }
      const ch = this.text[this.#i]!;
      if (this.#step(ch)) this.#i += 1;
    }
  }

  #step(ch: string): boolean {
    if (this.#phase === 'lead') {
      if (ch === '{') {
        this.#start = this.#i;
        this.#stack.push({ kind: 'object', obj: {}, expect: 'key_or_end' });
        this.#phase = 'body';
      }
      return true;
    }
    if (this.#scalar === 'string') return this.#stepString(ch);
    if (this.#scalar === 'number') return this.#stepNumber(ch);
    if (this.#scalar === 'literal') return this.#stepLiteral(ch);

    const frame = this.#stack[this.#stack.length - 1]!;
    if (ch === ' ' || ch === '\t' || ch === '\r' || ch === '\n') return true;

    if (frame.expect === 'colon') {
      if (ch !== ':') {
        this.#phase = 'dead';
        return true;
      }
      frame.expect = 'value';
      return true;
    }
    if (frame.expect === 'comma_or_end') {
      if (ch === ',') {
        frame.expect = frame.kind === 'object' ? 'key_or_end' : 'value';
        return true;
      }
      if ((ch === '}' && frame.kind === 'object') || (ch === ']' && frame.kind === 'array')) {
        return this.#closeContainer();
      }
      this.#phase = 'dead';
      return true;
    }
    if (frame.expect === 'key_or_end') {
      if (ch === '}' && frame.kind === 'object') return this.#closeContainer();
      if (ch === '"') {
        this.#beginString(true);
        return true;
      }
      this.#phase = 'dead';
      return true;
    }
    if (ch === '"') {
      this.#beginString(false);
      return true;
    }
    if (ch === '{') {
      this.#stack.push({ kind: 'object', obj: {}, expect: 'key_or_end' });
      return true;
    }
    if (ch === '[') {
      this.#stack.push({ kind: 'array', obj: [], expect: 'value' });
      return true;
    }
    if (ch === ']' && frame.kind === 'array' && Array.isArray(frame.obj) && frame.obj.length === 0) {
      return this.#closeContainer();
    }
    if (ch === '-' || (ch >= '0' && ch <= '9')) {
      this.#scalar = 'number';
      this.#buf = [ch];
      return true;
    }
    if (ch === 't' || ch === 'f' || ch === 'n') {
      this.#scalar = 'literal';
      this.#buf = [ch];
      return true;
    }
    this.#phase = 'dead';
    return true;
  }

  #beginString(key: boolean): void {
    this.#scalar = 'string';
    this.#readingKey = key;
    this.#buf = [];
    this.#esc = 0;
    this.#hex = '';
    this.#high = null;
  }

  #stepString(ch: string): boolean {
    if (this.#esc === 1) {
      this.#esc = 0;
      const mapping: Record<string, string> = {
        '"': '"',
        '\\': '\\',
        '/': '/',
        b: '\b',
        f: '\f',
        n: '\n',
        r: '\r',
        t: '\t',
      };
      if (mapping[ch] !== undefined) {
        this.#emitChar(mapping[ch]);
        return true;
      }
      if (ch === 'u') {
        this.#esc = 2;
        this.#hex = '';
        return true;
      }
      this.#phase = 'dead';
      this.#scalar = null;
      return true;
    }
    if (this.#esc === 2) {
      if (!isHex(ch)) {
        this.#phase = 'dead';
        this.#scalar = null;
        return true;
      }
      this.#hex += ch;
      if (this.#hex.length < 4) return true;
      this.#esc = 0;
      const code = parseInt(this.#hex, 16);
      this.#hex = '';
      if (this.#high !== null) {
        const high = this.#high;
        this.#high = null;
        if (code >= 0xdc00 && code <= 0xdfff) {
          this.#buf.push(String.fromCodePoint(0x10000 + ((high - 0xd800) << 10) + (code - 0xdc00)));
        } else {
          this.#buf.push(String.fromCharCode(high));
          this.#buf.push(String.fromCharCode(code));
        }
        return true;
      }
      if (code >= 0xd800 && code <= 0xdbff) {
        this.#high = code;
        return true;
      }
      this.#buf.push(String.fromCharCode(code));
      return true;
    }
    if (ch === '\\') {
      this.#esc = 1;
      return true;
    }
    if (ch === '"') {
      if (this.#high !== null) {
        this.#buf.push(String.fromCharCode(this.#high));
        this.#high = null;
      }
      const value = this.#buf.join('');
      this.#scalar = null;
      this.#buf = [];
      if (this.#readingKey) {
        const frame = this.#stack[this.#stack.length - 1]!;
        frame.key = value;
        frame.expect = 'colon';
        this.#readingKey = false;
      } else {
        this.#finishValue(value);
      }
      return true;
    }
    if (this.#high !== null) {
      this.#buf.push(String.fromCharCode(this.#high));
      this.#high = null;
    }
    this.#buf.push(ch);
    return true;
  }

  #emitChar(ch: string): void {
    if (this.#high !== null) {
      this.#buf.push(String.fromCharCode(this.#high));
      this.#high = null;
    }
    this.#buf.push(ch);
  }

  #stepNumber(ch: string): boolean {
    if ('0123456789.+-eE'.includes(ch)) {
      const prev = this.#buf[this.#buf.length - 1];
      if ((ch === '+' || ch === '-') && prev !== 'e' && prev !== 'E') {
        return this.#endNumber();
      }
      this.#buf.push(ch);
      return true;
    }
    return this.#endNumber();
  }

  #endNumber(): boolean {
    const raw = this.#buf.join('');
    this.#buf = [];
    this.#scalar = null;
    try {
      JSON.parse(raw);
    } catch {
      this.#phase = 'dead';
      return false;
    }
    this.#finishValue(JSON.parse(raw) as unknown, this.#i);
    return false;
  }

  #stepLiteral(ch: string): boolean {
    if (isAlpha(ch)) {
      this.#buf.push(ch);
      return true;
    }
    const word = this.#buf.join('');
    this.#buf = [];
    this.#scalar = null;
    const values: Record<string, unknown> = { true: true, false: false, null: null };
    if (!(word in values)) {
      this.#phase = 'dead';
      return false;
    }
    this.#finishValue(values[word], this.#i);
    return false;
  }

  #finishValue(value: unknown, end?: number): void {
    const frame = this.#stack[this.#stack.length - 1]!;
    const at = end ?? this.#i + 1;
    if (frame.kind === 'object') {
      const obj = frame.obj as Record<string, unknown>;
      const key = frame.key;
      if (key !== undefined) obj[key] = value;
      frame.expect = 'comma_or_end';
      if (this.#stack.length === 1 && key !== undefined) {
        this.fields.push({ key, value, offset: at });
      }
    } else {
      (frame.obj as unknown[]).push(value);
      frame.expect = 'comma_or_end';
    }
  }

  #closeContainer(): boolean {
    const frame = this.#stack.pop()!;
    if (this.#stack.length === 0) {
      this.complete = true;
      this.#end = this.#i + 1;
      this.#phase = 'trail';
      return true;
    }
    this.#finishValue(frame.obj);
    return true;
  }
}

function isHex(ch: string): boolean {
  return (ch >= '0' && ch <= '9') || (ch >= 'a' && ch <= 'f') || (ch >= 'A' && ch <= 'F');
}

function isAlpha(ch: string): boolean {
  return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z');
}

function utf8Bytes(s: string): Uint8Array {
  return new TextEncoder().encode(s);
}

function utf8Prefix(encoded: Uint8Array, room: number): string {
  let take = encoded.slice(0, room);
  while (take.length && (take[take.length - 1]! & 0xc0) === 0x80) {
    take = take.slice(0, -1);
  }
  if (take.length && take[take.length - 1]! >= 0x80) {
    const b = take[take.length - 1]!;
    let need = 1;
    if (b >= 0xf0) need = 4;
    else if (b >= 0xe0) need = 3;
    else if (b >= 0xc0) need = 2;
    let start = take.length - 1;
    while (start > 0 && (take[start]! & 0xc0) === 0x80) start -= 1;
    if (take.length - start < need) take = take.slice(0, start);
  }
  return new TextDecoder('utf-8', { fatal: false }).decode(take);
}

function fieldOf(obj: unknown, key: string): unknown {
  if (obj === null || obj === undefined || typeof obj !== 'object') return undefined;
  return (obj as Record<string, unknown>)[key];
}

/** JSON text carried by one provider chunk. Unknown shapes yield "". */
export function extractTextDelta(chunk: unknown): string {
  if (typeof chunk === 'string') return chunk;
  if (chunk instanceof Uint8Array) return new TextDecoder().decode(chunk);

  const eventType = fieldOf(chunk, 'type');
  if (eventType === 'content_block_delta') {
    const delta = fieldOf(chunk, 'delta');
    const deltaType = fieldOf(delta, 'type');
    if (deltaType === 'text_delta') {
      const text = fieldOf(delta, 'text');
      return typeof text === 'string' ? text : '';
    }
    if (deltaType === 'input_json_delta') {
      const text = fieldOf(delta, 'partial_json');
      return typeof text === 'string' ? text : '';
    }
    return '';
  }
  if (typeof eventType === 'string' && eventType.length > 0 && fieldOf(chunk, 'choices') === undefined) {
    return '';
  }

  const choices = fieldOf(chunk, 'choices');
  if (Array.isArray(choices) && choices.length > 0) {
    const delta = fieldOf(choices[0], 'delta');
    if (delta === undefined || delta === null) return '';
    const toolCalls = fieldOf(delta, 'tool_calls');
    if (Array.isArray(toolCalls) && toolCalls.length > 0) {
      const fn = fieldOf(toolCalls[0], 'function');
      const args = fieldOf(fn, 'arguments');
      if (typeof args === 'string') return args;
    }
    const content = fieldOf(delta, 'content');
    if (typeof content === 'string') return content;
  }
  return '';
}

/** Close a provider stream. Missing methods and errors are ignored. */
export async function closeProviderStream(stream: unknown): Promise<void> {
  if (stream === null || stream === undefined || (typeof stream !== 'object' && typeof stream !== 'function')) {
    return;
  }
  const obj = stream as {
    aclose?: () => unknown;
    close?: () => unknown;
    return?: () => unknown;
    controller?: { abort?: () => unknown };
  };
  for (const name of ['aclose', 'close', 'return'] as const) {
    const fn = obj[name];
    if (typeof fn !== 'function') continue;
    try {
      const result = fn.call(obj);
      if (result !== null && typeof result === 'object' && typeof (result as { then?: unknown }).then === 'function') {
        await (result as Promise<unknown>);
      }
    } catch {
      // Swallow close errors. The caller already has the chunks it saw.
    }
  }
  try {
    obj.controller?.abort?.();
  } catch {
    // Same as above.
  }
}
