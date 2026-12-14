import json
import math
import os
import sys

import pytest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
if not os.environ.get("ESJSON_TEST_INSTALLED"):
    # Test the source tree (python/ + target/{release,debug}/libesjson).
    sys.path.insert(0, os.path.join(ROOT, "python"))

import esjson  # noqa: E402

# A missing native backend is an error (a broken build would otherwise only
# test the stdlib against itself), unless it is disabled on purpose to test
# the fallback mode (ESJSON_DISABLE_NATIVE=1).
if not esjson.NATIVE and not os.environ.get("ESJSON_ALLOW_FALLBACK") and not os.environ.get("ESJSON_DISABLE_NATIVE"):
    raise RuntimeError(f"esjson native backend not loaded: {esjson.NATIVE_ERROR}")


def same(a, b):
    """Structural equality that also compares types, NaN and the sign of zero."""
    if type(a) is not type(b):
        return False
    if isinstance(a, float):
        if math.isnan(a):
            return math.isnan(b)
        return a == b and math.copysign(1, a) == math.copysign(1, b)
    if isinstance(a, dict):
        return list(a.keys()) == list(b.keys()) and all(same(a[k], b[k]) for k in a)
    if isinstance(a, (list, tuple)):
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b))
    return a == b


def outcome(fn, *args, **kwargs):
    """('ok', value) or ('err', type, str(exc), notes, extra) for comparison."""
    try:
        return ("ok", fn(*args, **kwargs))
    except RecursionError as e:  # message differs deliberately (depth limit)
        return ("err", RecursionError, None, None, None)
    except Exception as e:  # noqa: BLE001
        extra = (e.doc, e.pos, e.lineno, e.colno) if isinstance(e, json.JSONDecodeError) else None
        return ("err", type(e), str(e), getattr(e, "__notes__", None), extra)


def assert_same_outcome(expected, actual):
    if expected[0] == "ok" and actual[0] == "ok":
        assert same(expected[1], actual[1]), (expected[1], actual[1])
    else:
        assert expected == actual


@pytest.fixture
def check_loads():
    def check(s, **kw):
        exp = outcome(json.loads, s, **kw)
        act = outcome(esjson.loads, s, **kw)
        assert_same_outcome(exp, act)
        return act

    return check


@pytest.fixture
def check_dumps():
    def check(obj, **kw):
        exp = outcome(json.dumps, obj, **kw)
        act = outcome(esjson.dumps, obj, **kw)
        assert_same_outcome(exp, act)
        return act

    return check
