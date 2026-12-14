"""dump() writes in pieces of at least 64 KiB (docs/compatibility.md): the
pieces together are json.dump's text; after an error, what was written is a
prefix of what json.dump would have written; write errors pass through."""

import collections
import io
import json

import esjson
import pytest
from conftest import outcome
from hypothesis import given, settings
from hypothesis import strategies as st
from test_dumps import OPTIONS, SAMPLES, IntE, MyDict, MyInt, MyList, MyTuple, StrE, json_values

CHUNK = 64 * 1024


class Writer:
    """Collects the pieces passed to write()."""

    def __init__(self, fail_after=None, on_write=None):
        self.parts = []
        self.fail_after = fail_after
        self.on_write = on_write

    def write(self, s):
        if self.fail_after is not None and len(self.parts) >= self.fail_after:
            raise OSError("disk full")
        self.parts.append(s)
        if self.on_write:
            self.on_write(self)

    @property
    def text(self):
        return "".join(self.parts)


def big(n=4000, bad=None):
    doc = [{"id": i, "name": f"item {i} é", "tags": ["a", "\ud800" if i % 7 == 0 else "b"], "v": i * 0.5}
           for i in range(n)]
    if bad is not None:
        doc[bad]["tags"].append(bad_value())
    return doc


def bad_value():
    return object()


def run_both(doc, **opts):
    """(outcome, pieces) of esjson.dump and json.dump into a Writer."""
    results = []
    for lib in (esjson, json):
        w = Writer()
        results.append((outcome(lib.dump, doc, w, **opts), w))
    return results


@pytest.mark.parametrize("opts", OPTIONS, ids=[repr(o) for o in OPTIONS])
def test_text_is_the_stdlib(opts):
    for doc in SAMPLES + [big()]:
        (ours, w), (theirs, ref) = run_both(doc, **opts)
        assert ours == theirs  # also the notes
        assert w.text == ref.text if ours[0] == "ok" else ref.text.startswith(w.text)


def test_errors_like_json_dump():
    # json.dump's messages (its encoder words some differently from
    # json.dumps' before CPython 3.12), notes and partial output.
    import decimal

    class Null:
        def write(self, s):
            pass

    cases = [
        (object(), {}), ([1, {"a": [object()]}], {}), ({"a": {1: {(1, 2): 3}}}, {}), ({(1, 2): 3}, {"skipkeys": True}),
        ({"x": [float("nan")]}, {"allow_nan": False}), ({float("inf"): 1}, {"allow_nan": False}),
        (float("-inf"), {"allow_nan": False}), ({b"bytes": 1}, {}), ({"a": 1, 2: 3}, {"sort_keys": True}),
        ({decimal.Decimal(1): 2}, {}), ([set()], {"default": lambda o: (_ for _ in ()).throw(ValueError("nope"))}),
        (10**5000, {}), ("x", {"indent": 2.5}), ([1], {"separators": (",",)}),
        # Notes name the container by __name__ and the key as converted text.
        (MyList([1, object()]), {}), ({"k": MyDict(a=[object()])}, {}), (MyTuple((object(),)), {}),
        ({1: object()}, {}), ({1.5: [object()]}, {}), ({True: {None: object()}}, {}), ({float("nan"): object()}, {}),
        ({StrE.S: object()}, {}), ({IntE.A: [object()]}, {}), ({MyInt(7): object()}, {}),
        (collections.OrderedDict([(2, object())]), {"sort_keys": True}),
    ]
    for obj, opts in cases:
        assert outcome(esjson.dump, obj, Null(), **opts) == outcome(json.dump, obj, Null(), **opts), (obj, opts)


@pytest.mark.skipif(not esjson.NATIVE, reason="native backend (the fallback writes like json.dump)")
def test_pieces():
    # A small document: one write. A large one: pieces of at least 64 KiB
    # except the last, the first already before encoding ends.
    w = Writer()
    esjson.dump({"a": [1, 2]}, w)
    assert w.parts == ['{"a": [1, 2]}']
    for opts in ({}, {"indent": 2, "ensure_ascii": False}, {"sort_keys": True, "separators": (",", ":")}):
        doc = big(20000)
        w = Writer()
        esjson.dump(doc, w, **opts)
        assert w.text == json.dumps(doc, **opts)
        assert len(w.parts) >= 2
        assert all(len(p.encode("utf-8", "surrogatepass")) >= CHUNK for p in w.parts[:-1])
        assert all(len(p.encode("utf-8", "surrogatepass")) < 2 * CHUNK for p in w.parts)
    # A file object.
    f = io.StringIO()
    esjson.dump(big(20000), f, indent=1)
    assert f.getvalue() == json.dumps(big(20000), indent=1)


@pytest.mark.parametrize("n,bad", [(10, 5), (4000, 3999), (4000, 2000), (20000, 19000)])
def test_error_leaves_a_prefix(n, bad):
    # Same exception (type, message, notes) as json.dump; written so far: a
    # prefix of json.dump's partial output (nothing for a small document).
    doc = big(n, bad)
    (ours, w), (theirs, ref) = run_both(doc)
    assert ours == theirs and ours[0] == "err"
    assert ref.text.startswith(w.text)
    if not esjson.NATIVE:
        assert w.text == ref.text  # the stdlib itself
    elif len(json.dumps(big(n)[:bad])) < CHUNK:
        assert w.text == ""
    else:
        assert len(w.text) >= CHUNK


def test_write_errors_pass_through():
    # Like json.dump: the exception of write, without notes.
    for fail_after in (0, 1, 3):
        w, ref = Writer(fail_after), Writer(fail_after)
        ours, theirs = outcome(esjson.dump, big(20000), w), outcome(json.dump, big(20000), ref)
        assert ours == theirs == ("err", OSError, "disk full", None, None)
        # Both wrote whole pieces of the document before write failed.
        full = json.dumps(big(20000))
        assert full.startswith(w.text) and full.startswith(ref.text)
        assert len(w.parts) == len(ref.parts) == fail_after
    for fp in (object(), io.BytesIO()):
        assert outcome(esjson.dump, [1], fp)[:2] == outcome(json.dump, [1], fp)[:2]


@pytest.mark.skipif(not esjson.NATIVE, reason="native backend (the fallback writes like json.dump)")
def test_write_may_change_the_object():
    # write is Python code and may change what is being serialized; esjson
    # stays memory-safe (lists are re-read after every write).
    doc = big(20000)
    w = Writer(on_write=lambda _: doc.clear())
    esjson.dump(doc, w)
    assert w.text.endswith("]") and len(w.parts) == 2
    d = {f"k{i}": "x" * 100 for i in range(3000)}
    w = Writer(on_write=lambda _: d.clear())
    outcome(esjson.dump, d, w)  # json.dump raises RuntimeError here; esjson must not crash
    nested = [[i, "y" * 50] for i in range(5000)]
    w = Writer(on_write=lambda _: [x.clear() for x in nested])
    esjson.dump(nested, w)


def test_write_may_use_esjson():
    # Re-entrant: write may call esjson itself.
    seen = []
    w = Writer(on_write=lambda wr: seen.append(esjson.loads(esjson.dumps({"n": len(wr.parts)}))))
    esjson.dump(big(20000), w)
    assert seen == [{"n": i + 1} for i in range(len(w.parts))]


def test_encoder_classes():
    class Default(json.JSONEncoder):
        def default(self, o):
            return repr(o)

    class IterEnc(json.JSONEncoder):
        def iterencode(self, o, _one_shot=False):
            yield "a"
            yield "b"

    doc = big(20000)
    doc.append({1j})
    w = Writer()
    esjson.dump(doc, w, cls=Default)
    assert w.text == json.dumps(doc, cls=Default) and len(w.parts) > 1
    w = Writer()
    esjson.dump([1], w, cls=IterEnc)
    assert w.parts == ["a", "b"]


@settings(max_examples=300, deadline=None)
@given(json_values, st.sampled_from(OPTIONS))
def test_property(v, opts):
    (ours, w), (theirs, ref) = run_both(v, **opts)
    assert ours == theirs  # also the notes
    assert w.text == ref.text if ours[0] == "ok" else ref.text.startswith(w.text)


class ItemsDict(dict):
    def items(self):
        return [("x", 1)]


class IterList(list):
    def __iter__(self):
        return iter(["overridden"])


class LenDict(dict):
    def __len__(self):
        return 0


class FalseList(list):
    def __bool__(self):
        return False


def test_empty_containers_like_json_dump():
    # json.dump's encoder asks `if not obj` before it iterates (an empty
    # subclass is {} or [] whatever items()/__iter__ return); json.dumps'
    # C encoder may not (it changed in 3.14.11), so compare with json.dump.
    docs = [
        ItemsDict(), IterList(), ItemsDict(a=1), IterList([1]), LenDict(a=1), FalseList([1, 2]),
        [ItemsDict(), IterList(), {"k": LenDict(b=2)}], {"d": FalseList([3])},
    ]
    for doc in docs:
        for opts in ({}, {"indent": 2}, {"sort_keys": True}):
            (ours, w), (theirs, ref) = run_both(doc, **opts)
            assert ours == theirs, doc
            assert w.text == ref.text, (doc, opts, w.text, ref.text)
