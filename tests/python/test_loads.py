"""Differential tests: esjson.loads must behave exactly like json.loads."""

import decimal
import io
import json
from collections import OrderedDict

import pytest
from hypothesis import given, settings
from hypothesis import strategies as st

import esjson
from conftest import outcome, same

VALID = [
    "0", "-0", "1", "-1", "123456789012345678", "1234567890123456789", "-9223372036854775808",
    "9223372036854775808", "1" * 100, "-" + "9" * 300, "0.0", "-0.0", "1.5", "1e5", "1E5", "1e-5",
    "1E+5", "-1.5e-300", "1e400", "-1e400", "2.2250738585072011e-308", "4.9e-324", "0.1",
    "123.456e78", "NaN", "Infinity", "-Infinity", "true", "false", "null", '""', '"abc"',
    '"\\"\\\\\\/\\b\\f\\n\\r\\t"', '"\\u0000"', '"\\u00e9\\u20AC"', '"\\ud83d\\ude00"',
    '"\\ud800"', '"\\udc00"', '"\\ud800\\u0041"', '"\\ud800\\ud800"', '"\\udc00\\ud800"',
    '"\\ud83d\\ude00\\ud83d"', '"é€😀"', '"\x7f"', "[]", "{}", "[1]", "[1,2,3]", "[[[]]]",
    ' \t\n\r[ 1 , 2 ] \t\n\r', '{"a": 1}', '{"a": 1, "a": 2}', '{"": []}', '{"a": {"b": {"c": [null]}}}',
    '[1, "x", true, false, null, 1.5, {"k": "v"}, []]', '{"\\u00e9": 1, "é": 2}',
    '["' + "x" * 1000 + '"]', '{"key_' + "y" * 100 + '": 1}', '"a\\u0041b"',
]

INVALID = [
    "", " ", "[", "]", "{", "}", "[1,]", "[1 2]", "[1,,2]", "{,}", '{"a"}', '{"a":}', '{"a" 1}',
    '{"a":1,}', '{"a":1 "b":2}', "{1:2}", "{'a':1}", "'a'", '"abc', '"a\\', '"a\x01"', '"\\x"',
    '"\\u12"', '"\\u12g4"', '"\\ud800\\u12g4"', '"\\ud800\\u"', "01", "-", "-a", "+1", ".5", "1.",
    "1.e5", "1e", "1e+", "1e-", "--1", "0x10", "nul", "tru", "fals", "nan", "inf", "-inf",
    "Infinityx", "[NaN", "[1] 2", "1 2", "null null", '"a" "b"', "[\x00]", "\ufeff[1]", "[1]\x00",
    '{"a":1]', "[1}", "[[[[]]]", "\x00", '["\t"]', "[1,\n]", '{\n"a": 1,\n}',
    '{"a": [1, 2, {"b": tru}]}', "é", "[é]", '["é", x]', '"é\x01"',
]


@pytest.mark.parametrize("s", VALID)
def test_valid_str(s, check_loads):
    assert check_loads(s)[0] == "ok"


@pytest.mark.parametrize("s", VALID)
def test_valid_bytes(s, check_loads):
    for enc in ("utf-8", "utf-8-sig", "utf-16", "utf-16-le", "utf-16-be", "utf-32"):
        try:
            b = s.encode(enc, "surrogatepass")
        except UnicodeEncodeError:
            continue
        check_loads(b)
        check_loads(bytearray(b))


@pytest.mark.parametrize("s", INVALID)
def test_invalid(s, check_loads):
    r = check_loads(s)
    assert r[0] == "err"
    check_loads(s.encode("utf-8", "surrogatepass"))


@pytest.mark.parametrize(
    "b",
    [b"\xff", b'"\xff"', b'["\xc3"]', b'"\xed\xa0\x80"', b'"\xed\xa0\xbd\xed\xb8\x80"', b"\xef\xbb\xbf",
     b"\xef\xbb\xbf\xef\xbb\xbf1", b"\x00\x00\x00[", b"[\x00\x00\x00", b"\xff\xfe[\x00]\x00", b"1\x00",
     b'"\xf4\x90\x80\x80"', b'"\xc0\xaf"', b'"\xe0\x80\xaf"', b"12", b"1"],
)
def test_bytes_edge_cases(b, check_loads):
    check_loads(b)


def test_types_and_strict(check_loads):
    for bad in (None, 1, 1.5, [], memoryview(b"1"), object()):
        check_loads(bad)
    check_loads('"a\x01b"', strict=False)
    check_loads('{"a\nb": "c\td"}', strict=False)
    check_loads('"a\\u00"', strict=False)

    class S(str):
        pass

    class B(bytes):
        pass

    check_loads(S('{"a": [1]}'))
    check_loads(S("\ufeff1"))
    check_loads(B(b'{"a": [1]}'))


def test_hooks(check_loads):
    doc = '{"a": 1, "b": [1.5, 2, NaN, -Infinity, {"c": "d"}], "e": 12345678901234567890}'
    check_loads(doc, parse_float=decimal.Decimal)
    check_loads(doc, parse_int=float)
    check_loads(doc, parse_int=str, parse_float=str, parse_constant=str)
    check_loads(doc, object_hook=lambda d: sorted(d.items()))
    check_loads(doc, object_pairs_hook=OrderedDict)
    check_loads(doc, object_pairs_hook=list, object_hook=dict)
    check_loads('{"a": 1, "a": 2}', object_pairs_hook=list)
    calls = []

    def hook(d):
        calls.append(d)
        return d

    esjson.loads('[{"a": {"b": 1}}, {"c": 2}]', object_hook=hook)
    calls_std = []
    json.loads('[{"a": {"b": 1}}, {"c": 2}]', object_hook=lambda d: calls_std.append(d) or d)
    assert calls == calls_std

    def boom(_):
        raise KeyError("boom")

    check_loads('{"a": 1}', object_hook=boom)
    check_loads("[1.5]", parse_float=boom)
    check_loads("[NaN]", parse_constant=boom)
    check_loads("[1]", parse_int=boom)


def test_custom_decoder_classes(check_loads):
    class D(json.JSONDecoder):
        def __init__(self, **kw):
            super().__init__(object_hook=lambda d: ("D", d), **kw)

    class E(esjson.JSONDecoder):
        def __init__(self, **kw):
            super().__init__(parse_float=decimal.Decimal, **kw)

    class Raw(json.JSONDecoder):
        def raw_decode(self, s, idx=0):
            return ("raw", len(s)), len(s)

    for cls in (D, E, Raw, json.JSONDecoder, esjson.JSONDecoder):
        check_loads('{"x": [1.25]}', cls=cls)
        check_loads("[1,]", cls=cls)
    check_loads("[1]", cls=D, strict=False)


def test_decoder_methods():
    for dec_cls in (esjson.JSONDecoder, json.JSONDecoder):
        dec = dec_cls()
        assert dec.raw_decode('{"a": 1} trailing') == ({"a": 1}, 8)
        assert dec.raw_decode("xx[1, 2]yy", 2) == ([1, 2], 8)
        assert dec.raw_decode("é[1]é", 1) == ([1], 4)
    for args in [(" [1]",), ("[1]", 5), ("[1]", 3), ("[1", 0), ("é[1,]", 1), ("[1]", -1)]:
        assert outcome(esjson.JSONDecoder().raw_decode, *args) == outcome(json.JSONDecoder().raw_decode, *args)
    for s in ["[1]", " {} ", "[1] x", b"[1]"]:
        assert outcome(esjson.JSONDecoder().decode, s) == outcome(json.JSONDecoder().decode, s)


def test_load_file():
    assert esjson.load(io.StringIO('{"a": [1, 2]}')) == {"a": [1, 2]}
    assert esjson.load(io.BytesIO(b'{"a": [1, 2]}')) == {"a": [1, 2]}


def test_int_max_str_digits(check_loads):
    check_loads("1" * 4300)
    check_loads("1" * 4301)
    check_loads("[" + "9" * 5000 + "]")


def test_key_identity_and_cache():
    # Keys are deduplicated within one document (like the stdlib memo).
    r = esjson.loads('[{"name": 1}, {"name": 2}]')
    assert r[0].keys() == r[1].keys()
    k0, k1 = next(iter(r[0])), next(iter(r[1]))
    assert k0 is k1
    # Many distinct keys and colliding slots are still decoded correctly.
    doc = {f"k{i}": i for i in range(5000)}
    s = json.dumps([doc, doc])
    assert esjson.loads(s) == [doc, doc]


def test_large_document_roundtrip():
    doc = [{"id": i, "name": f"item {i} é", "tags": ["a", "b"], "price": i * 1.25, "ok": i % 2 == 0, "n": None}
           for i in range(20000)]
    s = json.dumps(doc)
    assert same(esjson.loads(s), json.loads(s))
    assert same(esjson.loads(s.encode()), json.loads(s))


json_values = st.recursive(
    st.none() | st.booleans() | st.integers() | st.floats(allow_nan=True) | st.text(),
    lambda children: st.lists(children) | st.dictionaries(st.text(), children),
    max_leaves=30,
)


@settings(max_examples=400, deadline=None)
@given(json_values, st.sampled_from([None, 0, 2, "\t"]), st.booleans())
def test_roundtrip_property(v, indent, ascii_):
    s = json.dumps(v, indent=indent, ensure_ascii=ascii_)
    assert same(esjson.loads(s), json.loads(s))


@settings(max_examples=1500, deadline=None)
@given(st.text(alphabet=st.sampled_from(list('[]{}",:0123456789-+.eE \\tnulrfaseINfiy\u00e9\ud800\x01/u')), max_size=40))
def test_random_text_property(s):
    assert_outcome = (outcome(json.loads, s), outcome(esjson.loads, s))
    exp, act = assert_outcome
    if exp[0] == "ok" and act[0] == "ok":
        assert same(exp[1], act[1])
    else:
        assert exp == act


@settings(max_examples=1500, deadline=None)
@given(st.binary(max_size=40))
def test_random_bytes_property(b):
    exp, act = outcome(json.loads, b), outcome(esjson.loads, b)
    if exp[0] == "ok" and act[0] == "ok":
        assert same(exp[1], act[1])
    else:
        assert exp == act


@pytest.mark.skipif("array_hook" not in (json.loads.__kwdefaults__ or {}), reason="CPython >= 3.15")
def test_array_hook(check_loads):
    doc = '[1, [2, [3]], {"a": [4, {"b": []}]}]'
    check_loads(doc, array_hook=tuple)
    check_loads(doc, array_hook=tuple, object_hook=lambda d: sorted(d))
    check_loads(doc, array_hook=lambda l: len(l), object_pairs_hook=list)
    check_loads("[1, 2,]", array_hook=tuple)

    class D(json.JSONDecoder):
        def __init__(self, **kw):
            super().__init__(array_hook=tuple, **kw)

    check_loads(doc, cls=D)


@pytest.mark.skipif("array_hook" in (json.loads.__kwdefaults__ or {}), reason="CPython < 3.15")
def test_array_hook_rejected_like_stdlib(check_loads):
    check_loads("[1]", array_hook=tuple)
