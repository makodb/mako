#!/usr/bin/env python3
"""Build identical C fixtures for pinned SQLite and the native Mako C API."""

import argparse
import ctypes
import hashlib
import json
from pathlib import Path
import re
import resource
import subprocess
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sqlite-directory", type=Path, required=True)
    parser.add_argument("--frontend", type=Path, required=True)
    parser.add_argument("--library", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if not (Path("/.dockerenv").exists() or Path("/run/.containerenv").exists()):
        parser.error("run native C checks inside the build container")
    sqlite = args.sqlite_directory.resolve(strict=True)
    frontend = args.frontend.resolve(strict=True)
    library = args.library.resolve(strict=True)
    reference = sqlite / "libsqlite3.so"
    verify_reference(sqlite, reference)
    specs_path = ROOT / "scripts/sql/capi_cases.json"
    specs = json.loads(specs_path.read_text())
    wrapper = ROOT / "sql/mako-sql-capi/tests/c_fixture.c"
    paths = [Path(__file__), specs_path, wrapper, library, reference,
             ROOT / "dependencies/sqlite-oracle/pin.toml", sqlite / "sqlite3.c",
             sqlite / "sqlite3.h", ROOT / "sql/mako-sql-capi/include/mako_sql.h"]
    paths += [frontend / "bindings/c/tests" / spec["file"] for spec in specs]
    inputs = {str(path): sha(path) for path in paths}
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    results = []
    suites = {}
    error = None

    def run(label, command, timeout=120):
        log = output / (label + ".log")
        started = time.monotonic()
        with log.open("x") as stream:
            result = subprocess.run(command, stdout=stream, stderr=subprocess.STDOUT,
                                    timeout=timeout, preexec_fn=disable_core)
        results.append({"label": label, "command": command,
                        "returncode": result.returncode,
                        "seconds": time.monotonic() - started,
                        "log": str(log), "log_sha256": sha(log)})
        result.check_returncode()
        return log.read_text()

    try:
        for spec in specs:
            name = spec["name"]
            source = frontend / "bindings/c/tests" / spec["file"]
            defines = ["-D" + spec["guard"]] if spec["guard"] else []
            common = ["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-I" + str(sqlite)]
            ref_binary = output / (name + "-sqlite")
            run(name + "-sqlite-build", common + defines + [str(source), str(reference),
                "-Wl,-rpath," + str(reference.parent), "-pthread", "-ldl", "-lm", "-o", str(ref_binary)])
            # The fixture body is shared byte for byte. Only its explicit open
            # calls and entry point are redirected in the Mako translation unit.
            adapted = output / (name + ".c")
            adapted.write_text('#define _POSIX_C_SOURCE 200809L\n#include <sqlite3.h>\n'
                'int mako_fixture_open(const char *, sqlite3 **);\n'
                'int mako_fixture_open_v2(const char *, sqlite3 **, int, const char *);\n'
                '#define sqlite3_open mako_fixture_open\n'
                '#define sqlite3_open_v2 mako_fixture_open_v2\n'
                '#define main fixture_main\n#include ' + json.dumps(str(source)) + '\n')
            binary = output / (name + "-mako")
            mode_flags = ["-DFIXTURE_VOID"] if spec["void"] else ["-DFIXTURE_PATHS=" + str(spec["paths"])]
            if suffix := spec.get("aux_suffix"):
                if spec["paths"] != 1 or not re.fullmatch(r"\.[A-Za-z0-9_-]+", suffix):
                    raise ValueError(f"invalid derived attachment suffix for {name}: {suffix!r}")
                mode_flags.append("-DFIXTURE_AUX_SUFFIX=" + json.dumps(suffix))
            run(name + "-mako-build", common + defines + mode_flags + [
                "-I" + str(ROOT / "sql/mako-sql-capi/include"), str(adapted), str(wrapper),
                "-Wl,--no-as-needed", str(library), "-Wl,--as-needed",
                "-Wl,-rpath," + str(library.parent), "-pthread", "-ldl", "-lm", "-o", str(binary)])
            cases = []
            for mode, count in spec["modes"].items():
                directory = output / (name + "-" + mode)
                directory.mkdir()
                command = [str(ref_binary)]
                if not spec["void"]:
                    command.append(mode)
                    command.extend(str(directory / ("db" + str(i))) for i in range(spec["paths"]))
                text = run(name + "-" + mode + "-sqlite", command, timeout=30)
                observations = [json.loads(line) for line in text.splitlines() if line.startswith("{")]
                if len(observations) != count:
                    raise ValueError(f"{name}/{mode}: expected {count} observations, got {len(observations)}")
                # SQLite permits this read-only counter to overlap. Its returned
                # value and every other lifecycle observation still must match.
                optional_overlap = name == "calls" and mode == "changes"
                if optional_overlap:
                    for row in observations:
                        row.pop("finished_early")
                cases.append({"mode": mode, "expected": observations,
                              "optional_overlap": optional_overlap})
            suites[name] = {"binary": str(binary), "binary_sha256": sha(binary),
                            "reference_binary_sha256": sha(ref_binary), "cases": cases}
            print(name, len(cases), "reference cases prepared", flush=True)
        for path, digest in inputs.items():
            if sha(path) != digest:
                raise ValueError(f"input changed during fixture build: {path}")
    except Exception as exc:
        error = repr(exc)
    report = {"inputs_sha256": inputs, "results": results, "suites": suites, "error": error,
              "scope": "Pinned SQLite observations and compiled native Mako consumers. Execute the native Rust integration cases to compare Mako results."}
    (output / "manifest.json").write_text(json.dumps(report, indent=2) + "\n")
    if error:
        raise SystemExit(error)


def verify_reference(directory, library):
    pin = tomllib.loads((ROOT / "dependencies/sqlite-oracle/pin.toml").read_text())
    if hashlib.sha3_256((directory / "sqlite3.c").read_bytes()).hexdigest() != pin["source_sha3_256"]:
        raise ValueError("reference source differs from pinned SQLite")
    header = (directory / "sqlite3.h").read_text()
    for macro, expected in [("SQLITE_VERSION", pin["version"]), ("SQLITE_SOURCE_ID", pin["source_id"])]:
        value = re.search(r'^#define\s+' + macro + r'\s+"([^"]+)"', header, re.M)
        if not value or value.group(1) != expected:
            raise ValueError(f"reference header differs from pinned {macro}")
    reference = ctypes.CDLL(str(library))
    for name, expected in [("sqlite3_libversion", pin["version"]), ("sqlite3_sourceid", pin["source_id"])]:
        function = getattr(reference, name)
        function.restype = ctypes.c_char_p
        function.argtypes = []
        if function().decode("ascii") != expected:
            raise ValueError(f"reference library differs from pinned {name}")


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def disable_core():
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


if __name__ == "__main__":
    main()
