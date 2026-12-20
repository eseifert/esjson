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


# Number literals followed by at least eight more bytes (the parser reads the
# digits of short integers eight bytes at a time), with every kind of
# character after them.
NUMBERS = [
    "0", "-0", "7", "-7", "10", "1234567", "-1234567", "12345678", "-12345678", "123456789", "00", "01",
    "-01", "007", "1.5", "-1.5", "12345.6789", "1e5", "1E5", "-1e-5", "1.", "1e", "1E", "1e+", "-",
    "--1", "-a", "0x10", "1234567.", "1234567e1", "1234567E1", "9" * 19, "9" * 20, "-" + "9" * 19,
]
TERMINATORS = ["", " ", ",", "]", "}", "\n", "\t", "\r", "x", ".", "e", "E", "+", "-", "\x00", "\x01", "\x0e", "\x7f", "é"]


@pytest.mark.parametrize("lit", NUMBERS)
def test_numbers_before_more_input(lit, check_loads):
    for t in TERMINATORS:
        for doc in (f"[{lit}{t}        ]", f"[{lit}{t}, 0, 0, 0, 0]", f'{{"k": {lit}{t}        }}', f"{lit}{t}        "):
            check_loads(doc)
            check_loads(doc.encode())
            check_loads(doc + "\u20ac")  # a str in UCS-2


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


# esjson checks the UTF-8 of bytes input only where it builds strings and
# validates the whole input once parsing fails: errors must still come out in
# the stdlib's order (UnicodeDecodeError first), and encoded surrogates must
# still be accepted.
LAZY_UTF8 = [
    b"[1,]\xff", b"[1 \xff", b"\xff[1]", b"[\xff]", b"[1, \xff]", b"[\xc3\xa9]", b'["\xc3\xa9\xe2\x82\xac", x]',
    b'{"\xff": 1}', b'{"a\xc3": 1}', b'{"a": 1}\xff', b'["\xc3\xa9", "\xc3"]', b'["' + b"a" * 100 + b'\xff"]',
    b'{"\xc3\xa9": 1, "\xc3\xa9": 2, "\xc3": 3}', b'{"\xc3\xa9": 1, "\xc3\xa9\xff": 2}',
    b'"\\u00e9\xff"', b'"\\ud800\xff"', b'"\xff\\n"', b'"\xed\xa0"', b'"\xed\xa0\x80\xff"',
    b'{"\xed\xa0\x80": "\xed\xb0\x80"}', b'[' + b'"\xc3\xa9",' * 50 + b'"\xed\xa0\x80"]',
    b'{"\xed\xa0\x80": 1, "\xed\xa0\x80": 2}', b'["\xed\xa0\x80", ]', b'["\xed\xa0\x80"', b'["\xed\xa0\x80", "\xff"]',
    b'["\xed\xa0\x80", x]', b'"\\ud83d\xed\xb8\x80"', b'"\xed\xa0\xbd\\ude00"', b'["\xc3\xa9", "\xed\xa0\x80", 1]',
    b"[" + b"1" * 5000 + b', "\xff"]', b"[" + b"1" * 5000 + b', "\xed\xa0\x80"]', b"[" + b"1" * 5000 + b', "\xc3\xa9"]',
    b'\xef\xbb\xbf["\xff"]', b'\xef\xbb\xbf["\xc3\xa9", ]', b'\xef\xbb\xbf"\xed\xa0\x80"',
    # Documents from 4 KiB on also use the value cache.
    b"[" + b'"ab", ' * 1000 + b'"\xff"]', b"[" + b'"ab", ' * 1000 + b'"\xed\xa0\x80", "ab"]',
    b"[" + b'"ab", ' * 1000 + b'"\xc3\xa9", "\xc3"]', b"[" + b'"ab", ' * 1000 + b"1,]", b"[" + b'"a\xff", ' * 1000 + b"1]",
    b"[" * 2000 + b'"\xff"', b"[" * 500 + b'"\xed\xa0\x80"', b"[" * 200 + b'"\xed\xa0\x80"' + b"]" * 200,
]


@pytest.mark.parametrize("b", LAZY_UTF8)
def test_bytes_utf8_checked_lazily(b, check_loads):
    check_loads(b)
    check_loads(bytearray(b))
    # Hooks see nothing of an input that is not valid UTF-8.
    for kw in ("object_hook", "object_pairs_hook", "parse_float", "parse_int", "parse_constant"):
        calls = []
        for lib in (json, esjson):
            seen = []
            res = outcome(lib.loads, b, **{kw: lambda *a, seen=seen: seen.append(a) or a[0]})
            calls.append((res[:2], seen))
        assert calls[0] == calls[1]


@pytest.mark.parametrize("n", range(1, 26))
def test_digit_runs(n, check_loads):
    # Digits are read up to eight at a time: every run length around those
    # steps and the 19 significant digits, at the end of the input or not.
    d = "9876543210123456789012345"[:n]
    for s in (d, "-" + d, "0." + d, d + "." + d, "1." + d + "e5", "0.000" + d, d + ".0" + d, f"[{d}]",
              f'{{"a": {d}.{d}}}', f"[{d}e-{n}, {d}]", f"[0.{d}x]", f"{d}5"):
        check_loads(s)
        check_loads(s.encode())


def test_input_checks_come_first_with_custom_decoder(check_loads):
    # json.loads rejects a BOM and wrong types before the decoder class is
    # involved; delegated calls (custom cls, no native backend) must too.
    class D(json.JSONDecoder):
        def decode(self, s, *args, **kwargs):
            return super().decode(s, *args, **kwargs)

    class S(str):
        pass

    for doc in ("\ufeff[1]", S("\ufeff[1]"), b"\xef\xbb\xbf[1]", "[1]", S("[1]"), 1, None):
        check_loads(doc, cls=D)
        check_loads(doc, cls=D, object_hook=dict)
        check_loads(doc, cls=D, no_such_option=1)  # the input error comes first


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


# One character of each str storage width (Latin-1, UCS-2, UCS-4): a document
# containing it is stored, and parsed, in that width.
WIDE = ["\u00e9", "\u20ac", "\U0001f600"]


@pytest.mark.parametrize("s", VALID + INVALID)
@pytest.mark.parametrize("wide", WIDE)
def test_each_str_width(s, wide, check_loads):
    # The same document embedded next to a wide character, before and after
    # (shifting error positions by characters, not bytes).
    for doc in (f'["{wide}", {s}]', f'[{s}, "{wide}"]', f'{{"{wide}{wide}": {s}}}', f"{s} {wide}"):
        check_loads(doc)
        check_loads(doc, strict=False)


@pytest.mark.parametrize("wide", WIDE)
def test_wide_str_details(wide, check_loads):
    w = wide
    docs = [
        f'"{w}"', f'"{w}\\n{w}"', f'"\\u00e9{w}\\ud83d\\ude00"', f'{{"{w}": 1, "a": "{w}", "{w}b": [], "a": 2}}',
        f'[{{"name": "{w}"}}, {{"name": "x"}}]', f'{{"{"k" * 70}{w}": 1, "{"k" * 70}": 2}}',
        f'"{w}\\ud800"', f'"{w}\\ud800\\udc00"', f'"{w}\\udc00\\ud800"', f'["{w}", 1.5, -2, 1e400, 12345678901234567890]',
        f'[1.000000000000000000000000001, "{w}", 9007199254740993]', f'["{w}" "x"]', f'["{w}",]', f'{{"{w}": 1,}}',
        f'"{w}\x01"', f'"{w}\\x"', f'"{w}\\u12g4"', f'"{w}', f'[{w}]', f"[1]{w}", f"\ufeff[\"{w}\"]",
        f"[NaN, Infinity, -Infinity, \"{w}\"]", f'["{w}", nul]', f'["{w}", {"[" * 10}',
    ]
    for doc in docs:
        check_loads(doc)
        check_loads(doc, strict=False)
        check_loads(doc, parse_int=str, parse_float=decimal.Decimal, parse_constant=repr)
        check_loads(doc, object_pairs_hook=list)


def test_wide_str_surrogates_and_keys(check_loads):
    # Lone surrogates stored as characters of the str (UCS-2), escaped or
    # not, next to each other (never combined, as in the stdlib).
    for doc in ['"\ud800"', '"\ud800\\udc00"', '"\\ud800\udc00"', '{"\udc00": "\ud800x"}', '["\ud83d", "\ude00"]',
                '"\U0001f600\ud800"']:
        check_loads(doc)
    # Keys of a wide document share one str object (key cache), ASCII or not.
    r = esjson.loads('[{"name": 1, "\u20ac": 2}, {"name": 3, "\u20ac": 4}]')
    assert [k for k in r[0]] == ["name", "\u20ac"]
    assert all(a is b for a, b in zip(r[0], r[1]))
    for w in WIDE:  # non-ASCII keys too (the stdlib memoizes every key)
        r = esjson.loads(f'[{{"a_{w}": 1, "b": 2}}, {{"a_{w}": 3, "b": 4}}, {{"{w * 40}": 5}}, {{"{w * 40}": 6}}]')
        assert all(a is b for a, b in zip(r[0], r[1]))
        assert next(iter(r[2])) == next(iter(r[3])) == w * 40
    r = esjson.loads('[{"name": 1, "\u20ac": 2}, {"name": 3, "\u20ac": 4}]')
    for k in r[0]:
        assert k.isascii() == (k == "name")  # narrowest representation
    assert esjson.loads('["\u20acabc", "abc\u20ac"]') == ["\u20acabc", "abc\u20ac"]
    big = {f"\u20ack{i}": [f"v\U0001f600{i}"] for i in range(3000)}
    s = json.dumps([big, big], ensure_ascii=False)
    assert esjson.loads(s) == [big, big]


@pytest.mark.parametrize("n", [0, 1, 5, 6, 10, 11, 20, 21, 22, 42, 43, 85, 86, 1000, 100_000])
def test_dicts_like_stdlib(n):
    # Same items, order and size as the stdlib's dicts (which insert one by
    # one), whether or not esjson creates them at their final size.
    import sys

    for keys in ([f"k{i}" for i in range(n)], [f"k{i % 7}" for i in range(n)], [f"\u20ac{i}" for i in range(n)]):
        members = ", ".join(f'"{k}": {i}' for i, k in enumerate(keys))
        doc = f"[{{{members}}}, {{{members}}}]"
        exp, act = json.loads(doc), esjson.loads(doc)
        assert act == exp
        for d, e in zip(act, exp):
            assert type(d) is dict and list(d) == list(e) and list(d.values()) == list(e.values())
            assert sys.getsizeof(d) == sys.getsizeof(e)
        nested = json.dumps({"a": [dict.fromkeys(keys[:50], [{}])], "b": {"c": dict.fromkeys(keys[:9])}})
        assert sys.getsizeof(esjson.loads(nested)["a"][0]) == sys.getsizeof(json.loads(nested)["a"][0])
    pairs = '{"b": 1, "a": 2, "b": 3, "c": {"x": 1, "x": 2}}'
    for kw in ({"object_pairs_hook": list}, {"object_hook": lambda d: sorted(d.items())}, {}):
        assert esjson.loads(pairs, **kw) == json.loads(pairs, **kw)


def test_decoder_methods():
    for dec_cls in (esjson.JSONDecoder, json.JSONDecoder):
        dec = dec_cls()
        assert dec.raw_decode('{"a": 1} trailing') == ({"a": 1}, 8)
        assert dec.raw_decode("xx[1, 2]yy", 2) == ([1, 2], 8)
        assert dec.raw_decode("é[1]é", 1) == ([1], 4)
        assert dec.raw_decode("\u20ac\U0001f600[\"\u20ac\"]x", 2) == (["\u20ac"], 7)
    for args in [(" [1]",), ("[1]", 5), ("[1]", 3), ("[1", 0), ("é[1,]", 1), ("[1]", -1), ("€[1,]", 1),
                 ("😀😀[1, x]", 2), ("€", 1), ("€", 3), ("😀 [1]", 1), ('😀"\\ud800"', 1), ("€[1] ", 0)]:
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
@given(st.text(alphabet=st.sampled_from(list('[]{}",:0123456789-+.eE \\tnulrfaseINfiy\u00e9\ud800\x01/u\x80\u20ac\uffff\U0001f600\U0010ffff\ufeff')),
               max_size=40))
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


def test_keys_of_open_objects_survive_cache_evictions(check_loads):
    # The keys of the members being parsed may be cache entries that inner
    # members evict; they must stay valid (esjson releases evicted entries
    # only when no open member uses them). Nesting beyond esjson's 32
    # tracked keys, thousands of evictions inside, every level checked.
    def nest(depth, inner):
        doc = inner
        for i in range(depth):
            doc = '{"outer%d": %s, "after%d": [%d, "x%d"]}' % (i, doc, i, i, i)
        return doc

    inner = "[" + ", ".join('{"k%d": "v%d", "w%d": %d}' % (i, i % 300, i, i) for i in range(6000)) + "]"
    for depth in (1, 5, 31, 32, 33, 60):
        doc = nest(depth, inner)
        for d in (doc, doc.encode()):
            r = check_loads(d)
            assert r[0] == "ok"
    # Small documents (the process-wide key cache), repeated.
    for i in range(50):
        check_loads(nest(40, '{"a%d": "b"}' % i))
