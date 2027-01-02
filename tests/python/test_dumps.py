"""Differential tests: esjson.dumps must behave exactly like json.dumps."""

import collections
import decimal
import enum
import io
import json
import math
import random
import sysconfig

import pytest
from hypothesis import given, settings
from hypothesis import strategies as st

import esjson
from conftest import outcome


class IntE(enum.IntEnum):
    A = 1


class StrE(str, enum.Enum):
    S = "s"


class FloatE(float, enum.Enum):
    F = 1.5


class MyInt(int):
    def __repr__(self):
        return "MyInt!"

    __str__ = __repr__


class MyFloat(float):
    def __repr__(self):
        return "MyFloat!"


class MyStr(str):
    def __str__(self):
        return "MyStr!"


class MyList(list):
    def __iter__(self):
        return iter(["overridden"])


class MyDict(dict):
    def items(self):
        return [("x", 1), ("y", 2)]


class MyTuple(tuple):
    pass


SAMPLES = [
    None, True, False, 0, -1, 1, 2**63 - 1, -(2**63), 2**63, 2**64, -(2**64), 10**100, 0.0, -0.0, 1.5, 0.1,
    1e16, 1e15, 1e-5, 1e-4, 5e-324, 1.7976931348623157e308, 123456789.123456789, float("nan"), float("inf"),
    float("-inf"), "", "abc", "é€😀", "\x00\x1f\x7f\x80", "  ", '"\\/\b\f\n\r\t', "\ud800", "a\udfffb",
    "😀", [], {}, (), [1, [2, [3, []]]], (1, (2,)), {"a": {"b": {}}},
    {"b": 1, "a": 2, "é": 3, "A": 4, "": 5}, {1: "int", 2.5: "float", True: "t", False: "f", None: "n"},
    {-0.0: 1, float("nan"): 2, float("inf"): 3}, {10**30: "big"}, IntE.A, StrE.S, FloatE.F, MyInt(5),
    MyInt(10**30), MyFloat(2.5), MyStr("sub"), MyList([1, 2]), MyDict(a=0), MyDict(), MyTuple((1, 2)),
    collections.OrderedDict([("z", 1), ("a", 2)]), {StrE.S: 1, IntE.A: 2, MyStr("k"): 3, MyInt(7): 4},
    [{"id": i, "v": [i * 0.5, str(i)]} for i in range(50)],
]

OPTIONS = [
    {},
    {"ensure_ascii": False},
    {"indent": 2},
    {"indent": 0},
    {"indent": -1},
    {"indent": "\t"},
    {"indent": "→"},
    {"indent": True},
    {"separators": (",", ":")},
    {"separators": (" , ", " : "), "indent": 1},
    {"separators": ("é", "ü"), "ensure_ascii": False},
    {"sort_keys": True},
    {"sort_keys": True, "indent": 3, "ensure_ascii": False},
    {"allow_nan": False},
    {"skipkeys": True},
    {"check_circular": False},
    {"default": repr},
]


@pytest.mark.parametrize("opts", OPTIONS, ids=[repr(o) for o in OPTIONS])
@pytest.mark.parametrize("i", range(len(SAMPLES)))
def test_samples(i, opts, check_dumps):
    check_dumps(SAMPLES[i], **opts)
    check_dumps([SAMPLES[i], {"k": SAMPLES[i]}], **opts)


KEY_EDGE_CASES = [
    "", "a", "x" * 31, "x" * 32, "x" * 33, "k" * 40, 'q"', "back\\slash", "tab\t", "\x7f", "\x1f" * 8, "é", "€uro",
    "😀", "\ud800", "x" * 31 + "é", "x" * 32 + '"',
]


@pytest.mark.parametrize("seps", [None, (",", ":"), (",", ": "), (", ", ":"), (" , ", ":"), ("", "")])
@pytest.mark.parametrize("ensure_ascii", [True, False])
def test_dict_keys(seps, ensure_ascii, check_dumps):
    # Short keys take a path that writes separators and key at once.
    d = {k: i for i, k in enumerate(KEY_EDGE_CASES)}
    opts = {"ensure_ascii": ensure_ascii}
    if seps is not None:
        opts["separators"] = seps
    check_dumps(d, **opts)
    check_dumps([d, {"a": d}, {}, {"b": []}], **opts)
    # A skipped first key: the next key is the first one written.
    check_dumps({(1,): 0, "a": 1, (2,): 2, "b": 3}, skipkeys=True, **opts)
    check_dumps({(1,): 0}, skipkeys=True, **opts)


SCALARS = [None, True, False, 0, 7, -7, 99, 100, -1000, 9999, 10_000, 2**30 - 1, 2**30, -(2**31), 1372701600000,
           2**60 - 1, -(2**60 - 1), 2**60, -(2**60), 2**63, -(2**70), 0.0, -0.0, 1.5,
           1e22, 1e-7, -123.456, 1 / 3, float("inf"), float("-inf"), float("nan"), "", "a", "x" * 32, "x" * 33,
           "y" * 5000, 'q"', "tab\t", "\x7f", "é", "€", "😀", "\ud800"]


def test_ints_at_digit_boundaries(check_dumps):
    # Exact ints of one and two 30-bit digits are read in place, longer
    # ones through the C API: every boundary, both signs, fresh objects (not
    # the cached small ints), as items, values and keys, on every path.
    vals = []
    for b in (0, 1, 29, 30, 31, 59, 60, 61, 62, 63, 64, 90, 91):
        for d in (-1, 0, 1):
            v = 2**b + d
            vals += [int(str(v)), int(str(-v))]
    docs = [vals, {"k": vals}, [{"v": v} for v in vals], {v: v for v in vals}, [[v] for v in vals]]
    for doc in docs:
        for kw in ({}, {"indent": 1}, {"separators": (",", ":")}, {"sort_keys": True}):
            check_dumps(doc, **kw)


@pytest.mark.parametrize("seps", [None, (",", ":"), (", ", ": "), (" , ", ":")])
@pytest.mark.parametrize("ensure_ascii", [True, False])
def test_runs_of_scalars(seps, ensure_ascii, check_dumps):
    # Lists of scalars are written in a tight run from their start: every
    # kind of scalar, in every order, runs ended by a container (the rest
    # takes the general loop), lists starting with a container, and long
    # lists that grow the buffer.
    opts = {"ensure_ascii": ensure_ascii}
    if seps is not None:
        opts["separators"] = seps
    rng = random.Random(1234)
    for n in (1, 2, 3, 10, 100, 5000):
        items = [rng.choice(SCALARS) for _ in range(n)]
        check_dumps(items, **opts)
        check_dumps([[], *items, {"a": items[:3]}, *items[::-1], [items]], **opts)
        check_dumps([{"k": 1}, *items], **opts)
        check_dumps([items, items], indent=2, **opts)
    # Errors inside a run carry the stdlib's notes (and leave no output).
    check_dumps([1, 2, "x", float("nan"), 3], allow_nan=False, **opts)
    check_dumps([1, 2.5, 2**64, float("inf")], allow_nan=False, **opts)
    check_dumps([[1, 2], [3, float("-inf")]], allow_nan=False, **opts)
    # Subclasses end a run (they are encoded by value, like the stdlib).
    class I(int):
        pass

    class S(str):
        pass

    check_dumps([1, I(2), 3, S("s"), "t", True, I(-5)], **opts)
    # Dict members with short keys and such values are written the same way.
    keys = KEY_EDGE_CASES + ["k%d" % i for i in range(40)]
    for n in (1, 2, 8, 100):
        d = {rng.choice(keys): rng.choice(SCALARS) for _ in range(n)}
        check_dumps(d, **opts)
        check_dumps([d, {"in": d, "list": [d, 1]}, {1: d, 2.5: "x", None: [], True: {}}], **opts)
        check_dumps({(1,): 1, **d, (2,): [d]}, skipkeys=True, **opts)
        check_dumps(d, sort_keys=True, indent=1, **opts)
    check_dumps({"a": 1, "b": "x", "c": float("nan"), "d": 2}, allow_nan=False, **opts)
    check_dumps({"a": {"b": [1, {"c": float("inf")}]}}, allow_nan=False, **opts)
    check_dumps({"a": 1, "b": object()}, **opts)
    # dump() writes runs of scalars through the general loop (it flushes
    # between items).
    data = [rng.choice(SCALARS) for _ in range(30000)]
    ours, theirs = io.StringIO(), io.StringIO()
    esjson.dump(data, ours, **opts)
    json.dump(data, theirs, **opts)
    assert ours.getvalue() == theirs.getvalue()


def test_errors(check_dumps):
    check_dumps(object())
    check_dumps([1, {"a": [object()]}])
    check_dumps({"a": {1: {(1, 2): 3}}})
    check_dumps({(1, 2): 3}, skipkeys=True)
    check_dumps({"x": [float("nan")]}, allow_nan=False)
    check_dumps({float("inf"): 1}, allow_nan=False)
    check_dumps({b"bytes": 1})
    check_dumps(b"bytes")
    check_dumps({1j: 2})
    check_dumps({"a": 1, 2: 3}, sort_keys=True)
    check_dumps({decimal.Decimal(1): 2})
    check_dumps(decimal.Decimal("1.5"))
    check_dumps({"a": 1, "b": set()}, default=list)
    check_dumps([set()], default=lambda o: (_ for _ in ()).throw(ValueError("nope")))
    check_dumps(10**5000)
    check_dumps({10**5000: 1})
    check_dumps("x", indent=2.5)
    check_dumps([1], separators=(b",", b":"))
    check_dumps([1], separators=(",",))
    check_dumps([1], indent=[1])


def test_circular(check_dumps):
    a = []
    a.append(a)
    check_dumps(a)
    d = {}
    d["d"] = d
    check_dumps(d)
    check_dumps([d])

    class Node:
        pass

    n = Node()
    check_dumps(n, default=lambda o: o)
    check_dumps(n, default=lambda o: [o])
    shared = [1, 2]
    check_dumps([shared, shared, {"a": shared}])


def test_circular_without_check_is_bounded():
    a = []
    a.append(a)
    with pytest.raises(RecursionError):
        esjson.dumps(a, check_circular=False)

    class Node:
        pass

    with pytest.raises(RecursionError):
        esjson.dumps(Node(), default=lambda o: Node(), check_circular=False)
    with pytest.raises(RecursionError):
        esjson.dumps(Node(), default=lambda o: Node())


def test_default_and_cls(check_dumps):
    class Point:
        def __init__(self, x, y):
            self.x, self.y = x, y

    def default(o):
        if isinstance(o, Point):
            return {"x": o.x, "y": o.y}
        if isinstance(o, set):
            return sorted(o)
        raise TypeError("nope")

    data = {"p": Point(1, 2), "s": {3, 1, 2}, "nested": [Point(Point(0, 0), [1])]}
    check_dumps(data, default=default)
    check_dumps(data, default=default, indent=2, sort_keys=True)

    class Enc(json.JSONEncoder):
        def default(self, o):
            return default(o)

    class EsEnc(esjson.JSONEncoder):
        def default(self, o):
            return default(o)

    class IterEnc(json.JSONEncoder):
        def iterencode(self, o, _one_shot=False):
            yield "custom"

    class EncodeEnc(json.JSONEncoder):
        def encode(self, o):
            return "encode-override"

    class InitEnc(json.JSONEncoder):
        def __init__(self, **kw):
            kw["sort_keys"] = True
            kw["indent"] = 1
            super().__init__(**kw)

    for cls in (Enc, EsEnc, IterEnc, EncodeEnc, InitEnc, json.JSONEncoder, esjson.JSONEncoder):
        exp = outcome(json.dumps, data if cls not in (json.JSONEncoder, esjson.JSONEncoder, InitEnc) else [1, {"b": 1, "a": 2}], cls=cls)
        act = outcome(esjson.dumps, data if cls not in (json.JSONEncoder, esjson.JSONEncoder, InitEnc) else [1, {"b": 1, "a": 2}], cls=cls)
        assert exp == act, cls
    assert esjson.JSONEncoder(indent=2).encode({"a": [1]}) == json.JSONEncoder(indent=2).encode({"a": [1]})
    assert list(esjson.JSONEncoder().iterencode([1, 2])) == list(json.JSONEncoder().iterencode([1, 2]))


def test_mutation_during_dumps_is_safe():
    victim = [1, 2, 3, 4, 5]

    def evil(o):
        victim.clear()
        return None

    victim.insert(1, object())
    r_es = outcome(esjson.dumps, victim, default=evil)
    victim2 = [1, object(), 2, 3, 4, 5]

    def evil2(o):
        victim2.clear()
        return None

    r_std = outcome(json.dumps, victim2, default=evil2)
    assert r_es == r_std

    def run(dumps):
        d = {"a": object(), "b": 2, "c": 3}

        def evil3(o):
            d.clear()
            d.update({str(i): i for i in range(100)})
            return 1

        return outcome(dumps, d, default=evil3)

    # Mutating a dict while it is serialized must never crash; the result is
    # the same as the stdlib's (both iterate with PyDict_Next).
    assert run(esjson.dumps) == run(json.dumps)

    def run_nested(dumps):
        # The inner list loses its last owner (and its items) while it is
        # encoded: the encoder must hold its own reference and re-read sizes.
        outer = [[1, object(), 2, [3, 4]], 5]

        def evil4(o):
            inner = outer[0]
            outer.clear()
            inner.clear()
            return [inner, outer]

        return outcome(dumps, outer, default=evil4)

    assert run_nested(esjson.dumps) == run_nested(json.dumps)


def test_dict_tables(check_dumps):
    # Dict tables of every shape: str-only and general keys, deleted
    # entries, two-byte indices, split tables (an instance __dict__).
    holes = {str(i): i for i in range(50)}
    for k in ("0", "7", "49"):
        del holes[k]
    general = {i: str(i) for i in range(300)}
    del general[150]
    general["s"] = None

    class Obj:
        pass

    inst = Obj()
    inst.a, inst.b = 1, [2]
    for d in (holes, general, {str(i): i for i in range(1000)}, inst.__dict__, dict.fromkeys("abc")):
        check_dumps(d)
        check_dumps(d, sort_keys=True)
        check_dumps([d, d], check_circular=False)


def test_nested_containers_lose_their_owners():
    # Nested exact containers are encoded from borrowed references until
    # Python code may run (see dumps/lean.rs); default() then drops every
    # ancestor and the keys that lead to them, and allocates objects that
    # may reuse their memory. The encoding goes on like the stdlib's.
    def run(dumps):
        def make():
            leaf = [1, object(), "after", {"x": [2, 3]}]
            return {"".join(["k", str(i)]): {"".join(["m", str(i)]): [i, leaf if i == 3 else None, {"z": i}]}
                    for i in range(6)}

        root = make()

        def evil(o):
            for d in list(root.values()):
                for lst in d.values():
                    lst.clear()
                d.clear()
            root.clear()
            junk = [[object()] for _ in range(1000)]
            return ["replaced", len(junk)]

        return outcome(dumps, root, default=evil)

    expected = run(json.dumps)
    assert expected[0] == "ok"
    assert run(esjson.dumps) == expected
    assert run(esjson.dumpb) == ("ok", expected[1].encode())

    def run_error(dumps):
        # The same, but default() raises: the notes name keys and indexes of
        # containers that are no longer referenced by anyone else.
        root = {"".join(["outer", str(i)]): [{"".join(["inner", str(i)]): [object()]}] for i in range(3)}

        def evil(o):
            for v in list(root.values()):
                v[0].clear()
                v.clear()
            root.clear()
            raise ValueError("boom")

        return outcome(dumps, root, default=evil)

    assert run_error(esjson.dumps) == run_error(json.dumps)


def test_error_after_lone_surrogate(check_dumps):
    # An error after a lone surrogate was written raw (ensure_ascii=False):
    # the partial output was decoded as UTF-8 to be discarded, and the
    # UnicodeDecodeError replaced the error (a SystemError, without the
    # layout fast paths or in dump()).
    class Unknown:
        pass

    for doc in ({"\ud800x": Unknown()}, ["\udfff", Unknown()], {"a": ["\ud800", {"b": float("nan")}]}):
        for kw in ({"ensure_ascii": False}, {"ensure_ascii": False, "allow_nan": False}, {"ensure_ascii": False, "indent": 1}):
            check_dumps(doc, **kw)
            exp = outcome(json.dump, doc, io.StringIO(), **kw)
            assert outcome(esjson.dump, doc, io.StringIO(), **kw) == exp


def test_nested_errors_and_keys(check_dumps):
    # Errors at every depth of nested dicts and lists (notes with keys and
    # indexes), keys that take the general path (not str, long, escapes,
    # non-ASCII, skipped), and documents deeper than the lean levels.
    class Unknown:
        pass

    leaves = [float("nan"), Unknown(), 2**70, "\u00e9t\u00e9", "esc\"ape\n", "x" * 100, (1, 2), [], {}, ""]
    keys = ["a", "k" * 40, "\u00e9", "q\"", "\ud800x", "\u20ac" * 20, "\U0001f600", 1, 2.5, None, True, (1,), ""]
    for leaf in leaves:
        for key in keys:
            doc = {"top": [0, {"mid": {key: leaf, "after": [1]}}]}
            for kw in ({}, {"allow_nan": False}, {"skipkeys": True}, {"ensure_ascii": False},
                       {"separators": (",", ":")}, {"check_circular": False}):
                check_dumps(doc, **kw)
                check_dumps([doc], **kw)
    # Skipped first keys keep the next member first.
    check_dumps([{(1,): 1, "b": 2}, {(1,): 1}, {"a": {(1,): [1], "b": [2]}}], skipkeys=True)
    for depth in (30, 31, 32, 33, 40, 100):
        doc = leaf = []
        for i in range(depth):
            leaf.append({"d": [i]} if i % 2 else [i])
            leaf = leaf[-1]["d"] if i % 2 else leaf[-1]
        leaf.append(Unknown())
        check_dumps(doc)
        check_dumps(doc, default=lambda o: {"x": [1, 2]})
        check_dumps(doc, default=lambda o: o, check_circular=False)
    # Cycles through lean and general containers, found at every depth.
    a = [1, {"b": [2]}]
    a[1]["b"].append(a)
    check_dumps(a)
    check_dumps({"x": a})
    t = {"t": None}
    t["t"] = (1, [t])
    check_dumps(t)
    n = Unknown()
    check_dumps([[[n]]], default=lambda o: [[o]])


@pytest.mark.parametrize("distinct", [7, 100, 300])
def test_written_keys_are_never_confused(distinct):
    # Written keys are cached by object address within one call, from the
    # 8th dict on (dumps/lean.rs), as long as most keys are found there: the
    # dicts share their key objects. default() frees all of them and makes
    # new ones of the same size, which the allocator puts at the freed
    # addresses: they must not be taken for the old ones. With 300 keys there
    # are more than slots.
    def keys(letter):
        return ["".join([letter, str(i).zfill(3)]) for i in range(distinct)]

    def run(dumps, **kw):
        reused = []

        class Hook:
            pass

        def evil(o):
            old = {id(k) for k in rows[0]}
            for r in rows:
                if type(r) is dict:
                    r.clear()  # the last references to the (written) keys
            new = keys("b")
            reused.append(sum(id(k) in old for k in new))
            for r in rows[51:]:
                r.update(zip(new, range(distinct), strict=True))
            return None

        rows = [dict(zip(ks, range(distinct), strict=True)) for ks in [keys("a")] for _ in range(100)]
        rows.insert(50, [Hook()])
        return outcome(dumps, rows, default=evil, **kw), reused[0]

    for kw in ({}, {"separators": (",", ":")}, {"ensure_ascii": False}):
        expected, _ = run(json.dumps, **kw)
        assert expected[0] == "ok"
        result, reused = run(esjson.dumps, **kw)
        assert result == expected
        if not sysconfig.get_config_var("Py_GIL_DISABLED"):
            assert reused  # else the test shows nothing
        assert run(esjson.dumpb, **kw)[0] == ("ok", expected[1].encode())


@pytest.mark.parametrize("distinct", [1, 40, 100, 129, 300])
def test_many_distinct_keys(distinct, check_dumps):
    # More keys than the cache of written keys has slots: entries are replaced
    # all the time, in dicts that share their key objects.
    keys = [f"k{i}" + "x" * (i % 31) for i in range(distinct)]
    rows = [{k: i for i, k in enumerate(keys[r % 7 :] + keys[: r % 7])} for r in range(30)]
    check_dumps(rows)
    check_dumps(rows, separators=(",", ":"))


def test_keys_that_never_repeat(check_dumps):
    # The cache of written keys is dropped when it finds too few keys (after
    # 256 new ones) and made again 1024 dicts later: unique keys, then
    # repeated ones, through several such rounds, flat and nested.
    unique = [{f"u{i}_{j}": j for j in range(5)} for i in range(400)]
    repeated = [{"id": i, "name": "n", "tags": [], "sub": {"id": i}} for i in range(1500)]
    check_dumps(unique + repeated + unique + repeated + unique)
    check_dumps({f"user{i}": {f"friend{i}_{j}": {"since": j} for j in range(i % 4)} for i in range(3000)})


def test_dict_resized_during_dumps():
    # default() resizes the dict being encoded (a new keys object) or makes a
    # split table combined: the result matches the stdlib, which iterates
    # with PyDict_Next (or a snapshot of the items) as well.
    def run(dumps, make):
        d = make()

        def grow(o):
            for i in range(200):
                d[f"new{i}"] = i
            del d["a"]
            return "x"

        return outcome(dumps, d, default=grow)

    class Obj:
        pass

    def split():
        o = Obj()
        o.a, o.b, o.c = 1, object(), 3
        return o.__dict__

    for make in (lambda: {"a": 1, "b": object(), "c": 3}, lambda: {1: object(), "a": 2, "c": 3}, split,
                 # From inside a nested value: the dict's entries are read in
                 # place and must be read again after it.
                 lambda: {"a": 1, "b": [{"x": [object()]}], "c": 3}, lambda: {"a": 1, "b": {"y": object()}, "c": 3}):
        assert run(esjson.dumps, make) == run(json.dumps, make)
        assert run(esjson.dumpb, make) == ("ok", run(json.dumps, make)[1].encode())


def test_dump_file():
    f = io.StringIO()
    esjson.dump({"a": [1, 2]}, f, indent=1)
    assert f.getvalue() == json.dumps({"a": [1, 2]}, indent=1)

    class IterEnc(json.JSONEncoder):
        def iterencode(self, o, _one_shot=False):
            yield "a"
            yield "b"

    f = io.StringIO()
    esjson.dump([1], f, cls=IterEnc)
    assert f.getvalue() == "ab"


def test_dumpb():
    obj = {"a": ["é", 1.5, None]}
    assert esjson.dumpb(obj) == json.dumps(obj).encode()
    assert esjson.dumpb(obj, ensure_ascii=False) == json.dumps(obj, ensure_ascii=False).encode()
    assert esjson.dumpb("\ud800", ensure_ascii=False) == "\"\ud800\"".encode("utf-8", "surrogatepass")


# Outputs above 64 KiB are written directly into the result object; these
# cross that size (and several growth steps) in every output mode.
LARGE = [
    [{"id": i, "name": f"item {i}", "x": i * 0.5, "ok": i % 3 == 0, "n": None} for i in range(3000)],
    ["\u00e9t\u00e9 \u20ac \U0001f600 " * 4] * 2000,
    ["abc"] * 30000 + ["\u00e9"],
    ["abc"] * 30000 + ["\ud800"],
    {f"k{i}": list(range(i % 7)) for i in range(5000)},
]


@pytest.mark.parametrize("obj", LARGE, ids=range(len(LARGE)))
@pytest.mark.parametrize("kw", [{}, {"ensure_ascii": False}, {"indent": 2}, {"indent": "\u2192"},
                                {"separators": (",", "\u00b7")}, {"ensure_ascii": False, "indent": 1}])
def test_large_outputs(obj, kw, check_dumps):
    s = check_dumps(obj, **kw)[1]
    assert type(s) is str
    try:
        exp = s.encode("utf-8")
    except UnicodeEncodeError:
        exp = s.encode("utf-8", "surrogatepass")
    assert esjson.dumpb(obj, **kw) == exp
    f = io.StringIO()
    esjson.dump(obj, f, **kw)
    assert f.getvalue() == s


def test_large_output_error_midway():
    class Boom:
        pass

    def default(o):
        raise ValueError("boom")

    obj = ["x" * 100] * 3000 + [Boom()]
    for fn in (json.dumps, esjson.dumps, esjson.dumpb):
        with pytest.raises(ValueError, match="boom"):
            fn(obj, default=default)
    # The thread's buffer is still usable afterwards.
    assert esjson.dumps(["y" * 100] * 3000) == json.dumps(["y" * 100] * 3000)


def test_float_repr_exhaustive_random():
    rng = random.Random(1234)
    vals = []
    for _ in range(20000):
        bits = rng.getrandbits(64)
        vals.append(__import__("struct").unpack("<d", bits.to_bytes(8, "little"))[0])
    for e in range(-330, 310):
        vals.append(10.0**e if -324 < e < 309 else 0.0)
        vals.append(1.2345678901234567 * 10.0**e if -320 < e < 308 else 0.0)
    vals = [v for v in vals if math.isfinite(v)]
    assert esjson.dumps(vals) == json.dumps(vals)


json_values = st.recursive(
    st.none() | st.booleans() | st.integers() | st.floats(allow_nan=True, allow_infinity=True) | st.text(),
    lambda children: st.lists(children) | st.dictionaries(st.text() | st.integers() | st.floats(), children)
    | st.tuples(children, children),
    max_leaves=40,
)


@settings(max_examples=500, deadline=None)
@given(json_values, st.sampled_from(OPTIONS))
def test_property(v, opts):
    assert outcome(esjson.dumps, v, **opts) == outcome(json.dumps, v, **opts)


@pytest.mark.skipif(not hasattr(__import__("builtins"), "frozendict"), reason="CPython >= 3.15")
def test_frozendict(check_dumps):
    fd = __import__("builtins").frozendict

    class FD(fd):
        pass

    for obj in [fd(), fd(a=1, b=[fd(c=None)]), FD(), FD(b=1, a=2), {"x": fd(y=fd())}, [fd(z=1)] * 3]:
        for opts in OPTIONS:
            check_dumps(obj, **opts)
    check_dumps({fd(a=1): 1})
