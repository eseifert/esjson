"""Concurrency: correct results and no crashes when many threads use esjson
at once, including while other threads mutate the containers being
serialized. On free-threaded builds (3.13t+) these run truly in parallel."""

import json
import sys
import sysconfig
import threading

import esjson
import pytest

FREE_THREADED = bool(sysconfig.get_config_var("Py_GIL_DISABLED"))
N_THREADS = 8


def run_threads(target, n=N_THREADS):
    errors = []
    barrier = threading.Barrier(n)

    def wrapper(i):
        try:
            barrier.wait()
            target(i)
        except BaseException as e:  # noqa: BLE001
            errors.append(e)

    threads = [threading.Thread(target=wrapper, args=(i,)) for i in range(n)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert not errors, errors


def test_parallel_loads_and_dumps():
    docs = [json.dumps({"id": i, "items": [{"k": j, "v": f"s{j}" * 3, "f": j / 7} for j in range(200)]}) for i in range(N_THREADS)]

    def work(i):
        for _ in range(50):
            obj = esjson.loads(docs[i])
            assert obj == json.loads(docs[i])
            assert esjson.dumps(obj) == docs[i]
            assert esjson.loads(esjson.dumpb(obj, sort_keys=True)) == obj

    run_threads(work)


@pytest.mark.skipif(
    not esjson.NATIVE and bool(sysconfig.get_config_var("Py_GIL_DISABLED")) and sys.version_info < (3, 15),
    reason="fallback mode is the stdlib, whose json encoder crashes here on free-threaded CPython 3.14",
)
def test_concurrent_mutation_does_not_crash():
    shared_list = list(range(1000))
    shared_dict = {str(i): i for i in range(1000)}
    stop = threading.Event()

    def mutate():
        k = 0
        while not stop.is_set():
            k += 1
            shared_list.append(k)
            try:
                shared_list.pop(0)
            except IndexError:  # the other mutator cleared it
                pass
            shared_dict[f"x{k % 50}"] = k
            shared_dict.pop(f"x{(k + 25) % 50}", None)
            if k % 100 == 0:
                shared_list.clear()
                shared_list.extend(range(1000))

    def dump(_):
        for _ in range(200):
            out = esjson.dumps({"l": shared_list, "d": shared_dict})
            json.loads(out)  # always well-formed

    mutators = [threading.Thread(target=mutate) for _ in range(2)]
    for t in mutators:
        t.start()
    try:
        run_threads(dump, 4)
    finally:
        stop.set()
        for t in mutators:
            t.join()


def test_gc_state_is_preserved_across_threads():
    import gc

    was = gc.isenabled()
    try:
        gc.disable()
        run_threads(lambda i: esjson.loads("[" * 50 + "]" * 50))
        assert not gc.isenabled()
        gc.enable()
        run_threads(lambda i: esjson.loads("[" * 50 + "]" * 50))
        assert gc.isenabled()
    finally:
        (gc.enable if was else gc.disable)()


def test_runtime_reports():
    # Documented in the README: esjson never re-enables the GIL.
    if FREE_THREADED and hasattr(sys, "_is_gil_enabled"):
        assert not sys._is_gil_enabled()
