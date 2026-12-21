"""Module-level behaviour: limits, GC state, patching, loading, subinterpreters."""

import gc
import json
import os
import subprocess
import sys
import sysconfig

import pytest

import esjson


def test_api_surface():
    assert esjson.__all__ == json.__all__
    for name in json.__all__:
        assert hasattr(esjson, name)
    assert esjson.JSONDecodeError is json.JSONDecodeError
    assert issubclass(esjson.JSONEncoder, json.JSONEncoder)
    assert issubclass(esjson.JSONDecoder, json.JSONDecoder)
    assert esjson.decoder.JSONDecodeError is json.JSONDecodeError


@pytest.mark.skipif(esjson.NATIVE, reason="fallback mode (ESJSON_DISABLE_NATIVE=1)")
def test_fallback_mode_is_the_stdlib():
    # Without the native backend: the reason is public, the depth limit is
    # kept but not enforced, there is no key cache, dump() writes like
    # json.dump (chunk by chunk).
    assert esjson.NATIVE_ERROR
    old = esjson.get_max_depth()
    try:
        esjson.set_max_depth(10)
        assert esjson.get_max_depth() == 10
        deep = "[" * 50 + "]" * 50
        assert esjson.loads(deep) == json.loads(deep)
    finally:
        esjson.set_max_depth(old)
    esjson.set_key_cache(True)
    assert esjson.get_key_cache() is False
    writes = []

    class W:
        def write(self, s):
            writes.append(s)

    esjson.dump({"a": [1, 2]}, W())
    expected = []
    json.dump({"a": [1, 2]}, type("W", (), {"write": lambda self, s: expected.append(s)})())
    assert writes == expected


def test_native_switches():
    # ESJSON_DISABLE_NATIVE forces the fallback; ESJSON_REQUIRE_NATIVE turns
    # an unavailable backend into an ImportError; both are ignored under -I.
    code = "import esjson; print(esjson.NATIVE, esjson.NATIVE_ERROR)"
    pkg = os.path.dirname(os.path.dirname(os.path.abspath(esjson.__file__)))
    base = dict(os.environ, PYTHONPATH=pkg)
    base.pop("ESJSON_DISABLE_NATIVE", None)
    base.pop("ESJSON_REQUIRE_NATIVE", None)

    def run(*flags, **env):
        return subprocess.run([sys.executable, *flags, "-c", code], capture_output=True, text=True,
                              env=dict(base, **env))

    r = run(ESJSON_DISABLE_NATIVE="1")
    assert r.stdout.strip() == "False disabled by ESJSON_DISABLE_NATIVE", r.stderr
    r = run(ESJSON_DISABLE_NATIVE="1", ESJSON_REQUIRE_NATIVE="1")
    assert r.returncode != 0 and "ImportError" in r.stderr and "ESJSON_REQUIRE_NATIVE" in r.stderr
    if esjson.NATIVE:
        assert run(ESJSON_REQUIRE_NATIVE="1").stdout.strip() == "True None"
        # -I ignores the environment (and PYTHONPATH: run from the package's parent).
        r = subprocess.run([sys.executable, "-I", "-c", "import sys; sys.path.insert(0, %r); " % pkg + code],
                           capture_output=True, text=True, env=dict(base, ESJSON_DISABLE_NATIVE="1"))
        assert r.stdout.strip() == "True None", r.stderr


@pytest.mark.skipif(not esjson.NATIVE, reason="native backend")
def test_depth_limit():
    old = esjson.get_max_depth()
    try:
        esjson.set_max_depth(10)
        assert esjson.loads("[" * 10 + "]" * 10) is not None
        with pytest.raises(RecursionError):
            esjson.loads("[" * 11 + "]" * 11)
        with pytest.raises(RecursionError):
            esjson.loads('{"a":' * 11 + "1" + "}" * 11)
        deep = []
        cur = deep
        for _ in range(20):
            cur.append([])
            cur = cur[0]
        with pytest.raises(RecursionError):
            esjson.dumps(deep)
        with pytest.raises(ValueError):
            esjson.set_max_depth(0)
    finally:
        esjson.set_max_depth(old)
    assert esjson.get_max_depth() == old == 1024


def test_hostile_nesting_is_cheap():
    for doc in ("[" * 10_000_000, "{\"a\":" * 2_000_000, "[{\"a\":" * 1_000_000):
        with pytest.raises(RecursionError):
            esjson.loads(doc)


def test_gc_state_preserved():
    was = gc.isenabled()
    try:
        gc.disable()
        esjson.loads('[{"a": [1, 2]}]')
        assert not gc.isenabled()
        gc.enable()
        esjson.loads('[{"a": [1, 2]}]')
        assert gc.isenabled()
        with pytest.raises(json.JSONDecodeError):
            esjson.loads("[1,")
        assert gc.isenabled()
        # Hooks run user code: the GC must not be paused for them.
        seen = []
        esjson.loads('[{"a": 1}]', object_hook=lambda d: seen.append(gc.isenabled()) or d)
        assert seen == [True]
    finally:
        (gc.enable if was else gc.disable)()


def test_patch_stdlib():
    code = (
        "import json, esjson; esjson.patch_stdlib();"
        "assert json.loads is esjson.loads and json.dumps is esjson.dumps;"
        "print(json.dumps({'a': [1, 2.5]}))"
    )
    env = dict(os.environ, PYTHONPATH=os.pathsep.join(sys.path))
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, env=env, check=True)
    assert out.stdout.strip() == '{"a": [1, 2.5]}'


@pytest.mark.skipif(not esjson.NATIVE, reason="native backend")
def test_library_path_is_absolute_and_inside_package_or_checkout():
    path = esjson._native.library_path
    assert os.path.isabs(path)
    root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    pkg = os.path.dirname(os.path.abspath(esjson.__file__))
    assert path.startswith(pkg) or path.startswith(root) or os.environ.get("ESJSON_LIBRARY")


def test_environment_override_ignored_in_isolated_mode():
    # -I implies -E: ESJSON_LIBRARY must not be honoured.
    env = dict(os.environ, ESJSON_LIBRARY="/nonexistent/libevil.so", PYTHONPATH=os.pathsep.join(sys.path))
    code = "import sys; sys.path[:0] = %r; import esjson; print(esjson.NATIVE)" % (sys.path,)
    out = subprocess.run([sys.executable, "-I", "-c", code], capture_output=True, text=True, env=env, check=True)
    assert out.stdout.strip() == "True"


@pytest.mark.skipif(sys.version_info < (3, 14), reason="concurrent.interpreters is 3.14+")
def test_subinterpreter_falls_back_to_stdlib():
    from concurrent import interpreters

    interp = interpreters.create()
    try:
        interp.exec(
            "import sys; sys.path[:0] = %r\n"
            "import esjson\n"
            "assert not esjson.NATIVE\n"
            "assert esjson.loads('[1, {\"a\": 2}]') == [1, {'a': 2}]\n" % (sys.path,)
        )
    finally:
        interp.close()


def test_entry_points_forward_unusual_calls():
    from conftest import outcome

    calls = [
        ((), {"s": "[1]"}),
        (("[1]",), {"strict": False}),
        (("[1]",), {"bogus": 1}),
        (("[1]", "extra"), {}),
        ((), {}),
        (("[1.5]",), {"parse_float": str, "cls": None}),
    ]
    for args, kw in calls:
        assert outcome(esjson.loads, *args, **kw) == outcome(json.loads, *args, **kw), (args, kw)
    dump_calls = [
        ((), {"obj": [1]}),
        (([1],), {"bogus": 1}),
        (([1], 2), {}),
        (([1, [2]],), {"indent": 1 << 17}),
        (([1, [2]],), {"indent": -3}),
        (([1, [2]],), {"indent": False}),
        (([1],), {"separators": [",", ":"]}),
        (([1],), {"separators": (",", ":", "!")}),
        (([1],), {"ensure_ascii": 0, "sort_keys": "yes", "check_circular": [], "allow_nan": None}),
    ]
    for args, kw in dump_calls:
        assert outcome(esjson.dumps, *args, **kw) == outcome(json.dumps, *args, **kw), (args, kw)


def test_entry_points_look_like_functions():
    import inspect

    assert inspect.signature(esjson.loads) == inspect.signature(json.loads) or "array_hook" not in str(
        inspect.signature(json.loads)
    )
    assert list(inspect.signature(esjson.dumps).parameters) == list(inspect.signature(json.dumps).parameters)
    if esjson.NATIVE:
        assert repr(esjson.loads) == "<built-in function loads>"
        assert esjson.loads.__module__ == "esjson"


@pytest.mark.skipif(not esjson.NATIVE, reason="native backend")
def test_process_wide_key_cache():
    import sysconfig

    free_threaded = bool(sysconfig.get_config_var("Py_GIL_DISABLED"))
    old = esjson.get_key_cache()
    try:
        esjson.set_key_cache(True)
        a = esjson.loads('{"some_key": 1}')
        b = esjson.loads('{"some_key": 2}')
        shared = next(iter(a)) is next(iter(b))
        assert shared != free_threaded  # GIL builds share keys across calls
        # Many distinct and colliding keys: results stay exact.
        for i in range(5000):
            doc = {f"k{i}": i, f"k{i * 7919}": [i], "x" * (i % 70): None}
            assert esjson.loads(json.dumps(doc)) == doc
        # Reference counts do not drift (no leak, no premature release).
        key = next(iter(esjson.loads('{"refcount_probe": 0}')))
        before = sys.getrefcount(key)
        for _ in range(1000):
            esjson.loads('{"refcount_probe": 0}')
        assert sys.getrefcount(key) == before
        esjson.set_key_cache(False)
        assert not esjson.get_key_cache()
        c = esjson.loads('{"some_key": 3}')
        d = esjson.loads('{"some_key": 4}')
        assert next(iter(c)) is not next(iter(d))
        assert next(iter(c)) == "some_key"
    finally:
        esjson.set_key_cache(old)


OOM_SCRIPT = r"""
import resource, sys
import esjson

assert esjson.NATIVE
big = "x" * (32 << 20)
cases = {
    "dumps": lambda: esjson.dumps([big] * 32),
    "dumpb": lambda: esjson.dumpb([big] * 32),
    "dumps indent": lambda: esjson.dumps([[big]] * 32, indent=4),
    "loads escapes bytes": lambda: esjson.loads(escaped_bytes),
    "loads escapes str": lambda: esjson.loads(escaped_str),
    "loads array": lambda: esjson.loads(numbers),
}
escaped_bytes = b'["' + b"\\n" * (96 << 20) + b'"]'
escaped_str = '["' + "\\u00e9" * (40 << 20) + '"]'
numbers = b"[" + b"1," * (48 << 20) + b"1]"
soft, hard = resource.getrlimit(resource.RLIMIT_AS)
for name, case in cases.items():
    with open("/proc/self/status") as f:
        vm = next(int(line.split()[1]) for line in f if line.startswith("VmSize")) * 1024
    # Every case needs well over this much more memory.
    resource.setrlimit(resource.RLIMIT_AS, (vm + (64 << 20), hard))
    try:
        case()
        print(name, "no error")
    except MemoryError:
        print(name, "MemoryError")
    finally:
        resource.setrlimit(resource.RLIMIT_AS, (soft, hard))
print(esjson.loads(esjson.dumps({"still": ["alive"]})))
"""


@pytest.mark.skipif(not esjson.NATIVE or not sys.platform.startswith("linux"), reason="native backend, RLIMIT_AS")
def test_out_of_memory_raises_memory_error():
    # Buffers that grow with the input or output are allocated fallibly:
    # running out of memory raises MemoryError instead of aborting.
    env = dict(os.environ, PYTHONPATH=os.pathsep.join(sys.path))
    out = subprocess.run([sys.executable, "-c", OOM_SCRIPT], capture_output=True, text=True, env=env, timeout=300)
    assert out.returncode == 0, out.stderr[-2000:]
    lines = out.stdout.splitlines()
    assert lines[-1] == "{'still': ['alive']}", out.stdout
    assert all(line.endswith("MemoryError") for line in lines[:-1]), out.stdout


def test_key_cache_collisions_never_confuse_keys():
    # These keys have the same 64-bit hash in esjson's key caches (the second
    # half differs by 0x01 per byte, which the hash rotates onto a case flip
    # in the first half). A cache that trusted the hash would return the
    # first key for the second, the key confusion reported in other
    # libraries (orjson, Trail of Bits, 2026-12-10). Hits must compare bytes.
    first, second = "aaaaaaaabbbbbbbb", "AAAAAAAAcccccccc"
    old = esjson.get_key_cache()
    try:
        for enabled in (True, False):
            esjson.set_key_cache(enabled)
            # Across calls (the process-wide cache) ...
            assert esjson.loads(b'{"%s": false}' % first.encode()) == {first: False}
            assert esjson.loads(b'{"%s": true}' % second.encode()) == {second: True}
            assert esjson.loads('{"%s": 1}' % second) == {second: 1}
            # ... and within one document (the per-call cache).
            doc = '{"%s": 1, "%s": 2, "%s": 3}' % (first, second, first)
            assert esjson.loads(doc) == json.loads(doc) == {first: 3, second: 2}
            assert esjson.loads(doc.encode()) == {first: 3, second: 2}
    finally:
        esjson.set_key_cache(old)


def test_value_cache_never_confuses_values():
    # Short ASCII string values of documents from 4 KiB on share one str per
    # value within the document. Values with the same cache hash (see the
    # key test above), evicted slots and values next to escapes, surrogates
    # and non-ASCII text must still come out exactly as in the stdlib.
    first, second = "aaaaaaaabbbbbbbb", "AAAAAAAAcccccccc"
    items = [first, second, "ab", "a\\u0062", "\\ud800", "\u00e9", "ab\\n", "x" * 32, "x" * 33]
    items += [f"v{i}" for i in range(3000)]  # more values than slots
    for doc in ("[" + ", ".join(f'"{v}"' for v in items * 2) + "]", json.dumps({"k": items * 2})):
        assert len(doc) > 4096
        for d in (doc, doc.encode("utf-8", "surrogatepass")):
            assert esjson.loads(d) == json.loads(d)
    # Sharing (documented in docs/compatibility.md) needs the str layout.
    if esjson.NATIVE and not os.environ.get("ESJSON_NO_FASTPATH"):
        r = esjson.loads(json.dumps(["status", "ok"] * 1000).encode())
        assert r[0] is r[2] and r[1] is r[3]


@pytest.mark.skipif(not esjson.NATIVE, reason="native backend")
def test_fast_path_layouts_verified_and_switchable():
    from esjson import _native as n

    layout = n._probe_layout(n._ob_type_offset())
    expected = (n.LAYOUT_LIST | n.LAYOUT_TUPLE | n.LAYOUT_FLOAT | n.LAYOUT_STR | n.LAYOUT_INT | n.LAYOUT_STR_KINDS
                | n.LAYOUT_BYTES)
    if sys.version_info >= (3, 12):
        expected |= n.LAYOUT_INT_TAG
        if not sysconfig.get_config_var("Py_GIL_DISABLED"):
            expected |= n.LAYOUT_DICT
    assert layout["flags"] == expected, layout
    # Also with the debug allocator, which fills the padding of str's state
    # word with garbage (tests run under it to catch uses after free).
    if not sysconfig.get_config_var("Py_GIL_DISABLED"):
        code = "from esjson import _native as n; print(n._probe_layout(n._ob_type_offset())['flags'])"
        env = dict(os.environ, PYTHONMALLOC="debug", PYTHONPATH=os.pathsep.join(sys.path))
        out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, env=env, check=True)
        assert int(out.stdout) == expected
    # ESJSON_NO_FASTPATH=1 disables them (the test-suite runs both ways in CI).
    code = "import esjson; print(esjson.dumps({'a': [1, 2.5, 'x', (None,)]}), esjson.loads('[\"ab\", [1]]'))"
    env = dict(os.environ, ESJSON_NO_FASTPATH="1", PYTHONPATH=os.pathsep.join(sys.path))
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, env=env, check=True)
    assert out.stdout.strip() == "{\"a\": [1, 2.5, \"x\", [null]]} ['ab', [1]]"
