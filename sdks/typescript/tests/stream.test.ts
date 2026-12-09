import { describe, it } from 'node:test';
import assert from 'node:assert/strict';

import { BYTE_CAP, IncrementalJsonParser } from '../src/stream.js';

function assertSplits(doc: string, expected: Record<string, unknown>): void {
  for (let i = 0; i <= doc.length; i++) {
    const parser = new IncrementalJsonParser();
    const fields = [...parser.feed(doc.slice(0, i)), ...parser.feed(doc.slice(i))];
    assert.equal(parser.complete, true, `split ${i}`);
    assert.deepEqual(parser.partialObject(), expected);
    assert.deepEqual(
      fields.map((f) => f.key),
      Object.keys(expected),
    );
    assert.deepEqual(JSON.parse(parser.jsonSlice()), expected);
  }
}

describe('incremental JSON parser', () => {
  it('simple object at every split', () => {
    const doc = '{"a":1,"b":"hi","c":true,"d":null,"e":false}';
    assertSplits(doc, { a: 1, b: 'hi', c: true, d: null, e: false });
  });

  it('escapes and surrogate pairs at every split', () => {
    const doc = '{"s":"a\\"b\\\\c\\n\\u0041\\uD83D\\uDE00"}';
    assertSplits(doc, { s: 'a"b\\c\nA\u{1F600}' });
  });

  it('nested braces and quotes', () => {
    const doc = '{"o":{"a":1,"b":[2,{"c":"}"}]},"s":"x{y}"}';
    assertSplits(doc, { o: { a: 1, b: [2, { c: '}' }] }, s: 'x{y}' });
  });

  it('whitespace, fences, prose, and trailing text', () => {
    const inner = '{ "n" : 1.5e1 , "ok" : true }';
    const expected = { n: 15, ok: true };
    for (const doc of [
      inner,
      '```json\n' + inner + '\n```',
      '```\n' + inner + '\n```',
      'Here is the object: ' + inner + ' thanks',
      '```json\n' + inner + '\n```\ntrailing',
    ]) {
      assertSplits(doc, expected);
    }
  });

  it('splits a unicode character', () => {
    assertSplits('{"city":"São Paulo"}', { city: 'São Paulo' });
  });

  it('caps accumulated text and stops parsing', () => {
    const body = '{"a":1}';
    const extra = 'y'.repeat(BYTE_CAP - Buffer.byteLength(body) + 40);
    const parser = new IncrementalJsonParser();
    const fields = [...parser.feed(body), ...parser.feed(extra)];
    assert.equal(parser.capped, true);
    assert.deepEqual(fields.map((f) => f.key), ['a']);
    assert.deepEqual(parser.feed('{"b":2}'), []);
  });

  it('does not parse an object that starts past the cap', () => {
    const parser = new IncrementalJsonParser();
    parser.feed('x'.repeat(BYTE_CAP));
    assert.equal(parser.capped, false);
    assert.deepEqual(parser.feed('{"a":1}'), []);
    assert.equal(parser.capped, true);
    assert.deepEqual(parser.partialObject(), {});
  });
});
