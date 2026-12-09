"""Every split point of the incremental JSON parser."""

from __future__ import annotations

import json

from contractgate.stream import BYTE_CAP, IncrementalJsonParser


def _collect(doc: str):
    """Feed ``doc`` one character at a time and at every split."""
    parser = IncrementalJsonParser()
    fields = []
    for ch in doc:
        fields.extend(parser.feed(ch))
    return parser, fields


def _assert_splits(doc: str, expected: dict) -> None:
    for i in range(len(doc) + 1):
        parser = IncrementalJsonParser()
        fields = parser.feed(doc[:i]) + parser.feed(doc[i:])
        assert parser.complete, (i, parser.text)
        assert parser.partial_object() == expected
        assert [f.key for f in fields] == list(expected)
        assert json.loads(parser.json_slice()) == expected


def test_simple_object_every_split():
    doc = '{"a":1,"b":"hi","c":true,"d":null,"e":false}'
    _assert_splits(doc, {"a": 1, "b": "hi", "c": True, "d": None, "e": False})


def test_escapes_and_surrogate_pair_every_split():
    doc = '{"s":"a\\"b\\\\c\\n\\u0041\\uD83D\\uDE00"}'
    parser, fields = _collect(doc)
    assert parser.complete
    assert fields[0].value == 'a"b\\c\nA\U0001f600'
    _assert_splits(doc, {"s": 'a"b\\c\nA\U0001f600'})


def test_nested_braces_and_quotes():
    doc = '{"o":{"a":1,"b":[2,{"c":"}"}]},"s":"x{y}"}'
    expected = {"o": {"a": 1, "b": [2, {"c": "}"}]}, "s": "x{y}"}
    _assert_splits(doc, expected)


def test_whitespace_fence_prose_and_trailing_text():
    inner = '{ "n" : 1.5e1 , "ok" : true }'
    docs = [
        inner,
        "```json\n" + inner + "\n```",
        "```\n" + inner + "\n```",
        "Here is the object: " + inner + " thanks",
        "```json\n" + inner + "\n```\ntrailing",
    ]
    expected = {"n": 15.0, "ok": True}
    for doc in docs:
        _assert_splits(doc, expected)


def test_unicode_character_split():
    doc = '{"city":"São Paulo"}'
    _assert_splits(doc, {"city": "São Paulo"})


def test_cap_stops_parsing_but_keeps_earlier_fields():
    body = '{"a":1}'
    extra = "y" * (BYTE_CAP - len(body.encode("utf-8")) + 40)
    parser = IncrementalJsonParser()
    fields = parser.feed(body)
    fields += parser.feed(extra)
    assert parser.capped
    assert [f.key for f in fields] == ["a"]
    more = parser.feed('{"b":2}')
    assert more == []
    assert parser.fields[-1].key == "a"


def test_cap_before_any_object_emits_nothing():
    parser = IncrementalJsonParser()
    parser.feed("x" * BYTE_CAP)
    assert parser.capped is False
    assert parser.feed('{"a":1}') == []
    assert parser.capped is True
    assert parser.partial_object() == {}


def test_offset_points_at_end_of_value():
    doc = '{"ab":"z"}'
    parser = IncrementalJsonParser()
    fields = parser.feed(doc)
    assert fields[0].offset == doc.index("}")  # index just after the closing quote
    assert doc[fields[0].offset - 1] == '"'
