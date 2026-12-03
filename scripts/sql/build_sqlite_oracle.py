#!/usr/bin/env python3
"""Build the fixed SQLite differential oracle inside the build container."""

import argparse
import hashlib
from pathlib import Path
import subprocess
import shutil
import tempfile
import tomllib
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[2]


def main():
    if not (Path("/.dockerenv").exists() or Path("/run/.containerenv").exists()):
        raise SystemExit("Build the SQLite oracle inside the Mako build container")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "build_sql/sqlite-oracle")
    parser.add_argument("--build-shared", action="store_true")
    parser.add_argument("--check-lifecycle", action="store_true")
    parser.add_argument("--check-read-view", action="store_true")
    parser.add_argument("--check-transaction-state", action="store_true")
    parser.add_argument("--build-differential", action="store_true")
    parser.add_argument("--check-schema-rollback", action="store_true")
    parser.add_argument("--check-writer-rollback", action="store_true")
    parser.add_argument("--check-interrupt", action="store_true")
    parser.add_argument("--check-successor", action="store_true")
    parser.add_argument("--check-reserved-lifecycle", action="store_true")
    parser.add_argument("--check-rollback-policy", action="store_true")
    parser.add_argument("--check-rollback-variants", action="store_true")
    parser.add_argument("--check-journal-query", action="store_true")
    parser.add_argument("--check-journal-transitions", action="store_true")
    parser.add_argument("--check-journal-options", action="store_true")
    parser.add_argument("--check-constraint-codes", action="store_true")
    parser.add_argument("--check-readonly", action="store_true")
    parser.add_argument("--check-attachment-histories", action="store_true")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    pin = tomllib.loads((ROOT / "dependencies/sqlite-oracle/pin.toml").read_text())
    archive = output / "source.zip"
    if not archive.exists():
        # Publish only a fully downloaded archive. A failed download is kept for
        # diagnosis without being accepted as the cache on the next invocation.
        download = output / "source.zip.download"
        with urllib.request.urlopen(pin["url"], timeout=60) as response:
            download.write_bytes(response.read())
        download.replace(archive)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != pin["archive_sha256"]:
        raise SystemExit(f"SQLite archive checksum mismatch: {archive}")
    with zipfile.ZipFile(archive) as source:
        files = {name: source.read(f'{pin["directory"]}/{name}') for name in (
            "sqlite3.c", "sqlite3.h", "sqlite3ext.h", "shell.c",
        )}
    if hashlib.sha3_256(files["sqlite3.c"]).hexdigest() != pin["source_sha3_256"]:
        raise SystemExit("SQLite source does not match its published release hash")
    for name, data in files.items():
        (output / name).write_bytes(data)
    # Compile the pinned engine once per invocation. The shell and every C
    # oracle then test the same object and compile-time capabilities. Rebuild
    # unconditionally so an old object is never accepted as a source cache.
    engine = output / "sqlite3.o"
    features = [
        "-DSQLITE_ENABLE_MATH_FUNCTIONS", "-DSQLITE_ENABLE_FTS5",
        "-DSQLITE_ENABLE_RTREE", "-DSQLITE_ENABLE_COLUMN_METADATA",
        "-DSQLITE_ENABLE_DBSTAT_VTAB",
    ]
    subprocess.run([
        "cc", "-O2", *features, "-c", "sqlite3.c", "-o", str(engine),
    ], cwd=output, check=True)
    binary = output / "sqlite3"
    subprocess.run([
        "cc", "-O2", *features, "shell.c", str(engine), "-lm", "-ldl",
        "-lpthread", "-o", str(binary),
    ], cwd=output, check=True)
    identity = subprocess.check_output([str(binary), "--version"], text=True).strip()
    if not identity.startswith(f'{pin["version"]} {pin["source_id"]} '):
        raise SystemExit(f"Unexpected SQLite oracle identity: {identity}")
    print(identity)
    print(f"SQLite oracle: {binary}")
    if args.build_shared:
        subprocess.run([
            "cc", "-O2", "-fPIC", "-shared", *features, "sqlite3.c", "-lm",
            "-ldl", "-lpthread", "-o", str(output / "libsqlite3.so"),
        ], cwd=output, check=True)
    if args.check_attachment_histories:
        oracle = output / "attachment-histories"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/attachment_histories.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        for name, count in [
            ("attachment_histories", 32),
            ("private_attachment_histories", 21),
            ("attachment_journal_histories", 4),
        ]:
            fixture = Path(tempfile.mkdtemp(prefix=name + "-", dir=output))
            subprocess.run([
                "python3", str(ROOT / "scripts/sql/check_attachment_histories.py"),
                "--oracle", str(oracle),
                "--fixtures", str(ROOT / f"sql/mako-sql/tests/fixtures/{name}.json"),
                "--expected-cases", str(count),
                "--pin", str(ROOT / "dependencies/sqlite-oracle/pin.toml"),
                "--evidence", str(fixture / "reference"),
            ], check=True)
            print(f"Attachment reference evidence: {fixture}")
    if args.check_readonly:
        oracle = output / "readonly"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/readonly.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        fixture = Path(tempfile.mkdtemp(prefix="readonly-", dir=output))
        subprocess.run([str(oracle), str(fixture / "database.sqlite")], check=True)
        shutil.rmtree(fixture)
    if args.check_constraint_codes:
        oracle = output / "constraint-codes"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/constraint_codes.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        subprocess.run([str(oracle)], check=True)
    if args.check_journal_options:
        oracle = output / "journal-options"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/journal_options.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        fixture = Path(tempfile.mkdtemp(prefix="journal-options-", dir=output))
        subprocess.run([str(oracle), str(fixture / "database.sqlite")], check=True)
        shutil.rmtree(fixture)
    if args.check_journal_transitions:
        oracle = output / "journal-transitions"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/journal_transitions.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        fixture = Path(tempfile.mkdtemp(prefix="journal-transitions-", dir=output))
        subprocess.run([str(oracle), str(fixture / "database.sqlite")], check=True)
        shutil.rmtree(fixture)
    if args.check_journal_query:
        oracle = output / "journal-query"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/journal_query.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        fixture = Path(tempfile.mkdtemp(prefix="journal-query-", dir=output))
        subprocess.run([str(oracle), str(fixture / "database.sqlite")], check=True)
        shutil.rmtree(fixture)
    if args.check_rollback_variants:
        oracle = output / "rollback-variants"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/rollback_variants.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        fixture = Path(tempfile.mkdtemp(prefix="rollback-variants-", dir=output))
        subprocess.run([str(oracle), str(fixture / "database.sqlite")], check=True)
        shutil.rmtree(fixture)
    if args.check_rollback_policy:
        oracle = output / "rollback-policy"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/rollback_policy.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        fixture = Path(tempfile.mkdtemp(prefix="rollback-policy-", dir=output))
        subprocess.run([str(oracle), str(fixture / "database.sqlite")], check=True)
        shutil.rmtree(fixture)
    if args.check_reserved_lifecycle:
        oracle = output / "reserved-lifecycle"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/reserved_lifecycle.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        fixture = Path(tempfile.mkdtemp(prefix="reserved-lifecycle-", dir=output))
        subprocess.run([str(oracle), str(fixture / "database.sqlite")], check=True)
        shutil.rmtree(fixture)
    if args.check_successor:
        oracle = output / "successor"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/successor.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        fixture = Path(tempfile.mkdtemp(prefix="successor-", dir=output))
        subprocess.run([str(oracle), str(fixture / "database.sqlite")], check=True)
        shutil.rmtree(fixture)
    if args.build_differential:
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/sql_differential.c"),
            str(engine), "-lm", "-ldl", "-lpthread",
            "-o", str(output / "sql-differential"),
        ], check=True)
    if args.check_interrupt:
        oracle = output / "interrupt"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/interrupt.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        subprocess.run([str(oracle)], check=True)
    if args.check_writer_rollback:
        oracle = output / "writer-rollback"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/writer_rollback.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        subprocess.run([str(oracle)], check=True)
    if args.check_schema_rollback:
        oracle = output / "schema-rollback"
        subprocess.run([
            "cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/schema_rollback.c"),
            str(engine), "-lm", "-ldl", "-lpthread", "-o", str(oracle),
        ], check=True)
        subprocess.run([str(oracle)], check=True)
    if args.check_lifecycle:
        lifecycle = output / "returning-finalize"
        subprocess.run([
            "cc", "-O2", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/returning_finalize.c"),
            str(engine), "-lm", "-ldl", "-lpthread",
            "-o", str(lifecycle),
        ], check=True)
        subprocess.run([str(lifecycle)], check=True)
    if args.check_read_view:
        read_view = output / "read-view"
        subprocess.run([
            "cc", "-O2", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/read_view.c"),
            str(engine), "-lm", "-ldl", "-lpthread",
            "-o", str(read_view),
        ], check=True)
        fixture = Path(tempfile.mkdtemp(prefix="read-view-", dir=output))
        # Keep the database and sidecars if an assertion fails.
        subprocess.run([str(read_view), str(fixture / "database.sqlite")], check=True)
        shutil.rmtree(fixture)
    if args.check_transaction_state:
        state = output / "transaction-state"
        subprocess.run([
            "cc", "-O2", "-I", str(output),
            str(ROOT / "scripts/sql/oracles/transaction_state.c"),
            str(engine), "-lm", "-ldl", "-lpthread",
            "-o", str(state),
        ], check=True)
        fixture = Path(tempfile.mkdtemp(prefix="transaction-state-", dir=output))
        subprocess.run([str(state), str(fixture / "database.sqlite")], check=True)
        shutil.rmtree(fixture)


if __name__ == "__main__":
    main()
