"""Build MongoDB's own test-libmongoc with the contract's pinned C driver sources."""

import fcntl
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from sources import CACHE, C_DRIVER, SPEC, digest, driver_source


ROOT = CACHE / "distributed-driver"
SOURCE = ROOT / f"mongo-c-driver-{C_DRIVER['version']}"
BUILD = ROOT / "build"
BINARY = BUILD / "src/libmongoc/test-libmongoc"


def _files(directory):
    return {p.relative_to(directory): digest(p.read_bytes()) for p in directory.rglob("*") if p.is_file()}


def build(offline=False):
    """Return the native test executable and its required working directory."""
    ROOT.mkdir(parents=True, exist_ok=True)
    with (ROOT / "build.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        # test-libmongoc opens its JSON files relative to the source tree at runtime.
        # Revalidate them and the C sources before using an incremental build.
        with tempfile.TemporaryDirectory(dir=ROOT) as tmp:
            pristine = driver_source(tmp, offline)
            if not SOURCE.exists():
                pristine.rename(SOURCE)
            elif _files(pristine) != _files(SOURCE):
                raise ValueError(f"upstream C driver source or test inputs changed in {SOURCE}")

        # Upstream links its test harness against the static library. The debug
        # configuration keeps assertions and avoids GCC's optimized format
        # truncation diagnostic in TestSuite.c under the build image.
        subprocess.run([
            "cmake", "-S", SOURCE, "-B", BUILD, "-DCMAKE_BUILD_TYPE=Debug",
            "-DENABLE_TRACING=OFF", "-DENABLE_SHARED=OFF", "-DENABLE_STATIC=ON",
            "-DENABLE_TESTS=ON", "-DENABLE_EXAMPLES=OFF", "-DENABLE_SASL=OFF",
            "-DENABLE_SSL=OPENSSL", "-DENABLE_CLIENT_SIDE_ENCRYPTION=OFF",
            "-DENABLE_ZSTD=ON", "-DENABLE_SNAPPY=ON", "-DENABLE_ZLIB=SYSTEM",
        ], check=True, stdout=sys.stderr)
        subprocess.run(["cmake", "--build", BUILD, "--target", "test-libmongoc", "-j", "8"],
                       check=True, stdout=sys.stderr)
        names = subprocess.check_output([BINARY, "--list-tests"], cwd=SOURCE, text=True).splitlines()
        for suite in selection():
            name = "/" + suite.removesuffix(".json")
            if names.count(name) != 1:
                raise RuntimeError(f"unexpected upstream test discovery for {name}")
        return BINARY, SOURCE


# TestSuite reports success even when individual subtests were skipped. The
# Debug build logs each attempted case, skip reason and executed operation.
def check_results(name, tests, report, log, only=None):
    result, = report["results"]
    if (result["status"] != "pass" or result["test_file"] != name or
            report["framework"]["skipLiveTests"] is not False or report["options"]["fork"] is not False):
        raise ValueError(f"missing live upstream result for {name}")
    parts = re.split(r"^running test: ", log, flags=re.M)
    if "SKIPPING test" in parts[0] or len(parts) != len(tests) + 1:
        raise ValueError(f"incomplete case discovery for {name}")
    passed, skipped = [], []
    for index, (test, block) in enumerate(zip(tests, parts[1:], strict=True)):
        description = test["description"]
        if block.splitlines()[0] != description:
            raise ValueError(f"unexpected case order in {name}#{index}")
        actual = [json.loads(line)["name"] for line in re.findall(r"mongoc: running operation: (.+)", block)]
        expected = [op["name"] for op in test["operations"]]
        if only is not None and index != only:
            reason = "skipped by MONGOC_JSON_SUBTEST"
        elif name == "/crud/unified/aggregate" and index in (3, 5):
            reason = "runOnRequirements not satisfied"
            requirement, = test["runOnRequirements"]
            maximum = requirement["maxServerVersion"]
            if maximum not in ("4.2.99", "4.3.99") or f"is higher than maxServerVersion ({maximum})" not in block:
                raise ValueError("expected pre-4.4 exclusion")
        else:
            reason = None
        if reason:
            if actual or f"SKIPPING test '{description}'. Reason: '{reason}" not in block:
                raise ValueError(f"wrong exclusion in {name}#{index}")
            skipped.append({"index": index, "description": description, "reason": reason})
        else:
            if "SKIPPING" in block or not actual or actual != expected:
                raise ValueError(f"unexpected skip or incomplete operation list in {name}#{index}")
            passed.append({"index": index, "description": description, "operations": len(actual)})
    if not passed:
        raise ValueError(f"no cases executed in {name}")
    return {"testFile": name, "passed": passed, "skipped": skipped}


def execute(binary, source, suite, uri, *, only=None):
    path = source / "src/libmongoc/tests/json" / suite
    tests = json.loads(path.read_bytes())["tests"]
    name = "/" + suite.removesuffix(".json")
    with tempfile.TemporaryDirectory() as directory:
        result = Path(directory) / "result.json"
        env = {"HOME": directory, "PATH": os.defpath, "MONGOC_TEST_URI": uri}
        if only is not None:
            selector = tests[only]["description"]
            if sum(selector in t["description"] for t in tests) != 1:
                raise ValueError("ambiguous MONGOC_JSON_SUBTEST selector")
            env["MONGOC_JSON_SUBTEST"] = selector
        job = subprocess.run([binary, "-f", "-d", "-l", name, "-F", result], cwd=source,
                             env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90)
        if job.returncode:
            raise RuntimeError(f"{suite} failed ({job.returncode})\n{job.stdout[-2000:]}")
        record = check_results(name, tests, json.loads(result.read_bytes()), job.stdout, only)
        record["sha256"] = digest(path.read_bytes())
        print(f"{suite} passed {len(record['passed'])}, skipped {len(record['skipped'])}", flush=True)
        return record


def selection():
    """Run every file with a V1 assertion link, including the other cases in it."""
    links = json.loads((SPEC / "v1/register.json").read_bytes())["inventory"]["assertionLinks"]
    files = sorted({key.split("#")[0] for key in links})
    if len(files) != 13 or any(not re.fullmatch(r"(?:[\w-]+/)+[\w-]+\.json", f) for f in files):
        raise ValueError("review changes to the V1 upstream file set")
    return files
