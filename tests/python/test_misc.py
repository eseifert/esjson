"""Module-level behaviour: limits, GC state, patching, loading, subinterpreters."""

import gc
import json
import os
import subprocess
import sys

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
