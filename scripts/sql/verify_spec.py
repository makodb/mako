#!/usr/bin/env python3
"""Check documented SQL contracts, their proofs, and isolated semantic controls."""

import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import upper_check as upper
from verus import verus_gate

SQL = Path("sql/verification")
STO = Path("crates/sto-core/src/protocol/verified")
DOCS = Path("docs/testing/turso-sql")
ROWID = Path("crates/mako-sql-storage/src/lib.rs")
AUDIENCE = DOCS / "c-api-audience.tsv"
SYMBOLS = DOCS / "c-api-symbols.tsv"
AREA = {
    "Application utilities": "utilities",
    "BLOBs and data transfer": "transfer",
    "Connection settings and callbacks": "connection",
    "Connections and errors": "connection",
    "Transaction state and changes": "connection",
    "Rows and metadata": "statements",
    "Statements and parameters": "statements",
}

# Each mutation must typecheck and break the indicated proof in isolation.
# A compilation failure, timeout or resource limit cannot satisfy a control.
CONTROLS = [
    ("connection", "busy_close_keeps_ownership",
     "} else if !deferred && retained(c) {", "} else if retained(c) {"),
    ("statements", "reset_keeps_bindings",
     "phase: Phase::Ready, error: 0, row: Seq::empty(), row_epoch: s.row_epoch + 1, ..s",
     "phase: Phase::Ready, error: 0, row: Seq::empty(), row_epoch: s.row_epoch + 1, "
     "bindings: empty_slots(s.bindings.len()), ..s"),
    ("utilities", "realloc_prefix_and_revocation",
     "alloc(Heap { blocks: h.blocks.remove(p), ..h }, n, bytes, post, q)",
     "alloc(h, n, bytes, post, q)"),
    ("transfer", "step_never_publishes_a_prefix",
     "dest: if k == src.len() { Some(src) } else { Some(b.original) }",
     "dest: Some(src.take(k as int))"),
    ("rowid", "order_and_inverse", "((value as u64) ^ (1u64 << 63))", "value as u64"),
    ("storage", "duplicate_rejected", "&& !c.has_null ==> a == b", "&& c.has_null ==> a == b"),
    ("refinement", "row_refines", "Some(Some(Cell::Member))\n            } else if old",
     "Some(None)\n            } else if old"),
    ("refinement", "ddl_frame", "} else if get(s,q).is_some() { Some(None) } else { d(q) },",
     "} else { Some(None) },"),
    ("transaction", "rejected_write_invalidates_cursor",
     "Command::RejectedWrite => y == Tx { epoch: x.epoch+1, ..x }",
     "Command::RejectedWrite => y == x"),
    ("transaction", "rollback_disables_inner_handles",
     "stack: tx.stack.take(i+1)", "stack: tx.stack.take(i)"),
    ("staging", "undo_one", "None => m.remove(entry.0)", "None => m"),
    ("protocol", "atomic_decision",
     "Some(|k: Key| overlay(tx.base,tx.writes,k))", "Some(tx.base)"),
    ("protocol", "recovery", "if a.id == id && a.known", "if a.known"),
]


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def read_table(path, key):
    with path.open(newline="") as f:
        rows = list(csv.DictReader(f, delimiter="\t"))
    result = {r[key]: r for r in rows}
    require(len(rows) == len(result), f"duplicate {key} in {path}")
    return result


def check_rowid(root):
    """Check the verified arithmetic is still the expression inside the byte codec."""
    production = (root / ROWID).read_text()
    model = (root / SQL / "rowid.rs").read_text()

    def body(source, name):
        match = re.search(rf"^pub (?:open spec )?fn {name}\b[^{{]*\{{([^}}]+)\}}", source, re.M)
        require(match, f"missing rowid function {name}")
        return re.sub(r"\s+", "", match[1])

    encoded = body(model, "ordered").replace("1u64", "1")
    decoded = body(model, "decoded").replace("1u64", "1").replace("word", "u64::from_be_bytes(bytes)")
    require(body(production, "rowid_key") == encoded + ".to_be_bytes()", "rowid_key changed")
    require(body(production, "decode_rowid") ==
            'letbytes:[u8;8]=key.try_into().map_err(|_|Error::Corrupt("rowidlength"))?;Ok('
            + decoded + ")", "decode_rowid changed")


def coverage(root):
    check_rowid(root)
    audience = read_table(root / AUDIENCE, "function")
    symbols = read_table(root / SYMBOLS, "name")
    reference = {k for k, r in symbols.items() if r["sqlite_export"] == "function"}
    require(audience.keys() == reference, "audience differs from SQLite reference exports")
    expected = {}
    excluded = []
    for name, row in audience.items():
        symbol = symbols[name]
        require(row["sqlite_3.50.4_prototype"] == symbol["sqlite_prototype"], name)
        for engine in ("rocksdb_export", "masstree_export"):
            flag = "yes" if symbol[engine] == "function" else "no"
            require(row[engine] == flag == row["rocksdb_export"], f"export mismatch for {name}")
        if row["proposed_audience"] == "Application":
            if row["rocksdb_export"] == "yes":
                expected[name] = AREA[row["area"]]
            else:
                excluded.append(name)
    require((len(expected), len(excluded)) == (135, 9), "review application scope change")
    contracts, proofs = {}, set()
    sources = root / SQL
    modules = set(re.findall(r"^pub mod (\w+);$", (sources / "verify.rs").read_text(), re.M))
    require(modules == {p.stem for p in sources.glob("*.rs") if p.stem != "verify"} |
            {"occ", "two_phase"}, "unaccounted proof module")
    trusted = verus_gate.trust_sites(sources) + verus_gate.trust_sites(root / STO)
    require(not trusted, f"unexpected trust sites {trusted}")
    for path in sorted(sources.glob("*.rs")):
        source = path.read_text()
        for match in re.finditer(r"^pub open spec fn (sqlite3_\w+)\(", source, re.M):
            name = match[1]
            require(name not in contracts, f"duplicate contract {name}")
            require(expected.get(name) == path.stem, f"unexpected contract {name} in {path}")
            contracts[name] = dict(module=path.stem, line=1 + source.count("\n", 0, match.start()),
                                   area=audience[name]["area"], prototype=symbols[name]["sqlite_prototype"])
        # Local proof modules use top-level functions and simple impl blocks.
        prefix = ""
        for line in source.splitlines():
            if impl := re.match(r"impl (\w+) \{", line):
                prefix = impl[1] + "::"
            if line == "}":
                prefix = ""
            if fn := re.match(r"\s*pub (?:proof )?fn (\w+)\b", line):
                proofs.add(f"verify::{path.stem}::{prefix}{fn[1]}")
    require(contracts.keys() == expected.keys(), f"missing contracts {expected.keys() - contracts.keys()}")
    for module, fn, _, _ in CONTROLS:
        require(f"verify::{module}::{fn}" in proofs, f"missing control target {fn}")
    return contracts, excluded, proofs


def verifier(cache, work):
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / f"verus-{upper.VERSION}-x86-linux.zip"
    if not archive.exists():
        url = f"https://github.com/verus-lang/verus/releases/download/release/{upper.VERSION}/{archive.name}"
        with tempfile.NamedTemporaryFile(dir=cache, delete=False) as tmp:
            try:
                subprocess.run(["curl", "--fail", "--location", "--proto", "=https", "--tlsv1.2",
                                "--max-time", "300", url], stdout=tmp, check=True)
                tmp.flush()
                require(hashlib.sha256(Path(tmp.name).read_bytes()).hexdigest() == upper.SHA,
                        "Verus download checksum mismatch")
                Path(tmp.name).replace(archive)
            finally:
                Path(tmp.name).unlink(missing_ok=True)
    with archive.open("rb") as f:
        require(hashlib.sha256(f.read()).hexdigest() == upper.SHA, "Verus archive checksum mismatch")
        with zipfile.ZipFile(f) as z:
            z.extractall(work)
    tools = work / "verus-x86-linux"
    for binary in ("verus", "rust_verify", "z3"):
        (tools / binary).chmod(0o755)
    return tools / "verus"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--cache", type=Path, required=True)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True)
    rustc = subprocess.check_output(["rustc", "--version"], text=True).strip()
    require(rustc.startswith("rustc 1.97.1 "), "use Rust 1.97.1")
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
    env = dict(os.environ, VERUS_USE_RUSTUP="0", VERUS_SYSROOT=sysroot, LD_LIBRARY_PATH=sysroot + "/lib")
    paths = [SQL / p.name for p in (ROOT / SQL).glob("*.rs")]
    paths += [STO / "occ.rs", STO / "two_phase.rs", AUDIENCE, SYMBOLS, ROWID,
              Path("scripts/sql/verify_spec.py"), Path("scripts/upper_check.py"),
              Path("scripts/verus/verus_gate.py"), Path("ci/sql.sh")]
    inputs = {p: (ROOT / p).read_bytes() for p in paths}
    with tempfile.TemporaryDirectory(dir=output) as temp:
        work = Path(temp)
        for path, data in inputs.items():
            (work / path).parent.mkdir(parents=True, exist_ok=True)
            (work / path).write_bytes(data)
        contracts, excluded, proofs = coverage(work)
        print(f"{len(contracts)} application contracts, {len(excluded)} unsupported", flush=True)
        executable = verifier(args.cache, work)

        def verify(label, options):
            command = [executable, "--triggers-mode", "silent", "--crate-type=lib", *options, "verify.rs"]
            log = output / f"{label}.log"
            result = subprocess.run(command, cwd=work / SQL, env=env, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT, text=True, timeout=180)
            log.write_text(result.stdout)
            print(f"{label} logged in {log}", flush=True)
            return result

        positive = verify("complete", ["--output-json", "--time-expanded"])
        report = verus_gate.load_report(positive.stdout)
        status = report["verification-results"]
        require(positive.returncode == 0 and status["success"] and status["is-verifying-entire-crate"]
                and status["errors"] == 0 and status["verified"] >= len(proofs), f"bad proof {status}")
        checked = verus_gate.functions(report)
        missing = proofs - {name for name, ok in checked.items() if ok}
        require(not missing, f"missing proof results {missing}")
        print(f"Verus checked {status['verified']} items with zero errors", flush=True)
        controls = []
        for module, fn, old, new in CONTROLS:
            path = work / SQL / f"{module}.rs"
            original = path.read_text()
            require(original.count(old) == 1, f"stale mutation in {module} for {fn}")
            path.write_text(original.replace(old, new))
            result = verify(fn, ["--verify-only-module", module, "--verify-function", fn])
            upper.validate_proof(result, reject=True)
            path.write_text(original)
            controls.append(f"{module}::{fn}")
        require(all((ROOT / p).read_bytes() == data for p, data in inputs.items()),
                "proof inputs changed during verification")
        result = dict(rustc=rustc, verus=upper.VERSION, verus_sha256=upper.SHA,
                      inputs={str(p): hashlib.sha256(b).hexdigest() for p, b in inputs.items()},
                      contracts=contracts, unsupported=excluded, checked=sorted(proofs),
                      verification=status, rejected=controls)
        print(f"Checked {len(proofs)} SQL proofs and harness functions")
        (output / "report.json").write_text(json.dumps(result, sort_keys=True, indent=2) + "\n")
        print(f"Rejected {len(controls)} semantic controls. Report in {output}/report.json")


if __name__ == "__main__":
    main()
