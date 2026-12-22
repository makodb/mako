"""Bounded offline test execution over one freshly compiled contract."""

from concurrent.futures import ProcessPoolExecutor
import gc
from io import StringIO
import multiprocessing
import os
import sys
import time
import unittest


DEFAULT_JOBS = min(6, len(os.sched_getaffinity(0)))
_MODULES = ()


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
