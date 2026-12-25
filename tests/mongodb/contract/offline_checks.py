"""Bounded offline test execution over one freshly compiled contract."""

from concurrent.futures import ProcessPoolExecutor
from contextlib import contextmanager
from copy import deepcopy
import gc
from io import StringIO
import multiprocessing
import os
import sys
import time
import unittest


DEFAULT_JOBS = min(6, len(os.sched_getaffinity(0)))
_MODULES = ()
_COVERAGE = None


@contextmanager
def shared_coverage():
    """Build one structural report before forking. Never store an observed verdict."""
    import contract
    global _COVERAGE
    if _COVERAGE is not None:
        raise RuntimeError("offline coverage is already active")
    # Like plan compilation, this walk allocates many short-lived containers.
    # Restore cycle detection before workers start or an exception escapes.
    with contract.defer_cycle_scans():
        _COVERAGE = contract.coverage(details=True)
    try:
        yield
    finally:
        _COVERAGE = None


def planned(*path):
    """Each test owns its projection, even with a single worker or shared fixtures."""
    import contract
    if _COVERAGE is None and len(path) >= 2 and path[0] == "fields":
        # Keep single-module checks inexpensive when only one command is needed.
        item = dict(contract.coverage(command=path[1])[path[1]])
        item.pop("optionEvidence", None)
        path = path[2:]
    else:
        item = _COVERAGE if _COVERAGE is not None else contract.coverage(details=True)
    for key in path:
        item = item[key]
    return deepcopy(item) if _COVERAGE is not None else item


def initialize(modules):
    # Children inherit the read-only plan cache via fork. Passing indices
    # avoids serializing mutable test cases and their class fixtures.
    global _MODULES
    _MODULES = modules


def initialize_worker(modules):
    # Only the short-lived forked workers freeze their inherited plans.
    # Allocations made by a test are still collected in the usual way.
    gc.freeze()
    initialize(modules)


def execute(index):
    module = _MODULES[index]
    output = StringIO()
    result = unittest.TextTestRunner(stream=output, verbosity=0).run(module)
    return index, result.testsRun, result.wasSuccessful(), output.getvalue()


def reconcile(counts, results):
    """Missing and duplicate modules fail closed, even after a passing test."""
    pending = dict(enumerate(counts))
    failed = False
    for index, ran, success, output in results:
        if not success:
            print(output, file=sys.stderr, end="")
            failed = True
        if index not in pending or pending.pop(index) != ran:
            raise ValueError("missing, duplicated or incomplete offline test module")
    if pending:
        raise ValueError("missing offline test module")
    if failed:
        raise SystemExit(1)


def evaluate(tests, jobs=DEFAULT_JOBS):
    if type(jobs) is not int or not 1 <= jobs <= 8:
        raise ValueError("offline check jobs must be between 1 and 8")
    count = tests.countTestCases()
    if not count:
        raise ValueError("no offline tests discovered")
    modules = tuple(m for m in tests if m.countTestCases())
    counts = [m.countTestCases() for m in modules]
    if sum(counts) != count:
        raise ValueError("offline discovery changed the test count")
    jobs = min(jobs, len(modules))
    start = time.monotonic()
    if jobs == 1:
        result = unittest.TextTestRunner().run(tests)
        if result.testsRun != count or not result.wasSuccessful():
            raise SystemExit(1)
    else:
        # No connection, library build, or deployment exists in this
        # process. Each discovered module runs with its fixtures intact.
        with ProcessPoolExecutor(max_workers=jobs, mp_context=multiprocessing.get_context("fork"),
                                 initializer=initialize_worker, initargs=(modules,)) as pool:
            reconcile(counts, pool.map(execute, range(len(modules))))
    seconds = round(time.monotonic() - start, 3)
    if jobs > 1:
        print(f"Ran {count} tests in {seconds:.3f}s with {jobs} offline workers\n\nOK", file=sys.stderr, flush=True)
    return {"tests": count, "modules": len(modules), "workers": jobs, "seconds": seconds}
