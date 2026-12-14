"""Introspection: esjson's API looks like the stdlib's to tools (help(), IDEs,
inspect-based libraries), in native and in fallback mode."""

import inspect
import json
import pydoc

import pytest

import esjson

FUNCTIONS = ["dump", "dumps", "load", "loads"]
CLASSES = {
    "JSONDecoder": ["__init__", "decode", "raw_decode"],
    "JSONEncoder": ["__init__", "default", "encode", "iterencode"],
}
EXTRAS = {
    "dumpb": "(obj, *, skipkeys=False, ensure_ascii=True, check_circular=True, allow_nan=True, indent=None, "
    "separators=None, default=None, sort_keys=False)",
    "get_max_depth": "() -> 'int'",
    "set_max_depth": "(depth: 'int') -> 'None'",
    "get_key_cache": "() -> 'bool'",
    "set_key_cache": "(enabled: 'bool') -> 'None'",
    "patch_stdlib": "() -> 'None'",
}


def test_public_names():
    assert esjson.__all__ == json.__all__
    for name in json.__all__:
        assert hasattr(esjson, name), name
    assert esjson.JSONDecodeError is json.JSONDecodeError
    assert issubclass(esjson.JSONDecoder, json.JSONDecoder)
    assert issubclass(esjson.JSONEncoder, json.JSONEncoder)
    assert isinstance(esjson.__version__, str)


@pytest.mark.parametrize("name", FUNCTIONS)
def test_function_signatures_match_the_stdlib(name):
    # Including the version-specific ones (array_hook only from CPython 3.15).
    ours, theirs = getattr(esjson, name), getattr(json, name)
    assert inspect.signature(ours) == inspect.signature(theirs)
    assert ours.__name__ == theirs.__name__ == name
    assert ours.__qualname__ == name
    assert ours.__module__ == "esjson"
    assert callable(ours)


@pytest.mark.parametrize("cls", CLASSES)
def test_class_signatures_match_the_stdlib(cls):
    ours, theirs = getattr(esjson, cls), getattr(json, cls)
    assert inspect.signature(ours) == inspect.signature(theirs)
    assert ours.__name__ == ours.__qualname__ == cls
    assert ours.__module__ == "esjson"
    for method in CLASSES[cls]:
        assert inspect.signature(getattr(ours, method)) == inspect.signature(getattr(theirs, method)), method
    # Instances too (bound methods).
    obj, ref = ours(), theirs()
    for method in CLASSES[cls]:
        if method != "__init__":
            assert inspect.signature(getattr(obj, method)) == inspect.signature(getattr(ref, method)), method


@pytest.mark.parametrize("name", EXTRAS)
def test_extension_signatures(name):
    fn = getattr(esjson, name)
    assert str(inspect.signature(fn)) == EXTRAS[name]
    assert fn.__name__ == name
    assert fn.__module__ == "esjson"


@pytest.mark.parametrize("name", FUNCTIONS + list(CLASSES) + list(EXTRAS))
def test_docstrings(name):
    doc = inspect.getdoc(getattr(esjson, name))
    assert doc and len(doc) > 20, name
    # No signature line left over in the docstring of builtins.
    assert "$module" not in doc and "\n--\n" not in doc


def test_help_renders():
    text = pydoc.render_doc(esjson, renderer=pydoc.plaintext)
    for name in FUNCTIONS + list(CLASSES) + ["dumpb", "NATIVE"]:
        assert name in text
    for name in FUNCTIONS:
        page = pydoc.render_doc(getattr(esjson, name), renderer=pydoc.plaintext)
        assert f"{name}(" in page
        assert ("sort_keys" if name.startswith("dump") else "object_hook") in page


def test_module_metadata():
    assert esjson.NATIVE in (True, False)
    assert (esjson.NATIVE_ERROR is None) == esjson.NATIVE
    assert esjson.__doc__ and "drop-in" in esjson.__doc__
    # The aliases that json users reach through the package.
    assert esjson.decoder is json.decoder and esjson.encoder is json.encoder and esjson.scanner is json.scanner
    assert esjson.detect_encoding is json.detect_encoding
