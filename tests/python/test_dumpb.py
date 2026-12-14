"""The specification of esjson.dumpb (docs/compatibility.md#dumpb):

dumpb(obj, **options) is exactly ``dumps(obj, **options).encode("utf-8",
"surrogatepass")`` for the options of dumps except ``cls`` (and no ``**kw``):
the same bytes, the same exceptions with the same messages and notes, the
same calls of ``default``, in native and in fallback mode.
"""

import json

import esjson
import pytest
from conftest import outcome, same
from hypothesis import given, settings
from hypothesis import strategies as st
from test_dumps import OPTIONS, SAMPLES, json_values


def reference(obj, **opts):
    return json.dumps(obj, **opts).encode("utf-8", "surrogatepass")


def check(obj, **opts):
    exp = outcome(reference, obj, **opts)
    act = outcome(esjson.dumpb, obj, **opts)
    if exp[0] == "ok":
        assert act[0] == "ok", act
        assert type(act[1]) is bytes
        assert act[1] == exp[1]
    else:
        assert act == exp


@pytest.mark.parametrize("opts", OPTIONS, ids=[repr(o) for o in OPTIONS])
@pytest.mark.parametrize("i", range(len(SAMPLES)))
def test_samples(i, opts):
    check(SAMPLES[i], **opts)


@settings(max_examples=300, deadline=None)
@given(json_values, st.sampled_from(OPTIONS))
def test_property(v, opts):
    check(v, **opts)


def test_errors():
    # Same exception type, message and notes as dumps (from the reference).
    check(object())
    check([1, {"a": [object()]}])
    check({"a": {1: {(1, 2): 3}}})
    check({"x": [float("nan")]}, allow_nan=False)
    check({"a": 1, 2: 3}, sort_keys=True)
    check([set()], default=lambda o: (_ for _ in ()).throw(ValueError("nope")))
    check(10**5000)
    check("x", indent=2.5)
    check([1], separators=(",",))
    a = []
    a.append(a)
    check(a)
    check([[[[]]]] * 3, check_circular=False)


def test_default_calls():
    # default() sees the same objects in the same order.
    def run(fn):
        calls = []

        def default(o):
            calls.append(type(o).__name__)
            return sorted(o) if isinstance(o, (set, frozenset)) else str(o)

        out = fn({"a": {3, 1}, "b": [frozenset({2}), complex(1, 2)], "c": {"d": b"x"}}, default=default)
        return out, calls

    assert run(esjson.dumpb) == run(reference)


def test_encoding():
    # Default: ASCII only.
    out = esjson.dumpb({"é€😀": ["\x00", "\ud800"]})
    assert out.isascii()
    # ensure_ascii=False: UTF-8; a lone surrogate as its 3-byte sequence
    # (surrogatepass), which json.loads and esjson.loads read back.
    for s in ("é€😀", "a\ud800b", "\udfff", "\ud83d\ude00", "\ud83d" "\ude00x\ud800"):
        out = esjson.dumpb({s: [s]}, ensure_ascii=False)
        assert out == reference({s: [s]}, ensure_ascii=False)
        assert same(json.loads(out), {s: [s]}) and same(esjson.loads(out), {s: [s]})
    # No BOM, no trailing newline, the separators and indentation of dumps.
    assert esjson.dumpb([1, {"a": 2}], indent=2) == json.dumps([1, {"a": 2}], indent=2).encode()
    assert not esjson.dumpb("x").startswith(b"\xef\xbb\xbf") and not esjson.dumpb([]).endswith(b"\n")


@pytest.mark.parametrize(
    "call",
    [
        lambda: esjson.dumpb(1, 2),
        lambda: esjson.dumpb(1, cls=None),
        lambda: esjson.dumpb(1, cls=json.JSONEncoder),
        lambda: esjson.dumpb(1, foo=1),
        lambda: esjson.dumpb(),
    ],
)
def test_arguments(call):
    # The options of dumps without cls and **kw: anything else is a TypeError.
    with pytest.raises(TypeError, match=r"^dumpb\(\)"):
        call()


def test_keyword_obj():
    assert esjson.dumpb(obj=[1]) == b"[1]"
