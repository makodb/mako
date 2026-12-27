#!/usr/bin/env python3
"""Check C fixture isolation and refusal of unavailable KV model contracts."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sqlite-directory", type=Path, required=True)
    parser.add_argument("--frontend", type=Path, required=True)
    parser.add_argument("--library", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    # The shared wrapper must also compile for the existing native consumers.
    wrapper = ROOT / "sql/mako-sql-capi/tests/c_fixture.c"
    for label, flags in [
        ("void", ["-DFIXTURE_VOID"]),
        ("zero-paths", ["-DFIXTURE_PATHS=0"]),
        ("attachment", ["-DFIXTURE_PATHS=1", '-DFIXTURE_AUX_SUFFIX=".aux"']),
        ("two-paths", ["-DFIXTURE_PATHS=2"]),
    ]:
        with (output / ("native-" + label + ".log")).open("x") as log:
            subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
                            "-fsyntax-only", "-I" + str(args.sqlite_directory),
                            "-I" + str(ROOT / "sql/mako-sql-capi/include"),
                            *flags, str(wrapper)], stdout=log, stderr=subprocess.STDOUT,
                           timeout=120, check=True)
    specs = output / "controls.json"
    source = ROOT / "sql/mako-sql-capi/tests/model_fixture_contract.c"
    specs.write_text(json.dumps([
        {"name": name, "file": str(source), "modes": {mode: 1},
         "guard": None, "paths": 1, "void": False, "aux_suffix": ".aux"}
        for name, mode in [("catalogs", "catalogs"), ("missing-contract", "unavailable")]
    ], indent=2) + "\n")
    command = [sys.executable, str(ROOT / "scripts/sql/build_capi_fixtures.py"),
               "--backend", "model", "--sqlite-directory", str(args.sqlite_directory),
               "--frontend", str(args.frontend), "--library", str(args.library),
               "--specs", str(specs), "--output", str(output / "fixtures")]
    with (output / "runner.log").open("x") as log:
        result = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, timeout=1800)
    report = json.loads((output / "fixtures/manifest.json").read_text())
    assert result.returncode == 1, "the negative control must fail the runner"
    assert report["error"] == "1 model comparisons failed", report["error"]
    positive, negative = report["model_results"]
    assert positive["suite"] == "catalogs" and positive["passed"]
    assert negative["suite"] == "missing-contract" and not negative["passed"]
    assert negative["execution"]["returncode"] == 1
    assert negative["parse_error"] is None
    assert negative["observations"] == report["suites"]["missing-contract"]["cases"][0]["expected"]
    assert "KV model contracts unavailable" in Path(negative["execution"]["log"]).read_text()
    print("C fixture catalogs are isolated; unavailable contracts cannot satisfy expected SQL errors")


if __name__ == "__main__":
    main()
