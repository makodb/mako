#!/usr/bin/env python3
"""Record public C declarations, native exports and remaining Rust stubs.

Run in the build container. An inventory reports gaps; it does not establish
behavioral compatibility. Declaration differences need review: opaque pointers
and same-width integer typedefs can differ without changing the binary ABI.
"""

import argparse
import csv
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sqlite-header", type=Path, required=True)
    parser.add_argument("--sqlite-library", type=Path, required=True)
    parser.add_argument("--frontend-header", type=Path, required=True)
    parser.add_argument("--frontend-source", type=Path, required=True)
    parser.add_argument("--library", action="append", required=True, metavar="NAME=PATH")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--clang", default="clang")
    parser.add_argument("--nm", default="nm")
    args = parser.parse_args()
    if not (Path("/.dockerenv").exists() or Path("/run/.containerenv").exists()):
        parser.error("run this compiler-based inventory inside the build container")
    libraries = {"sqlite": args.sqlite_library.resolve()}
    for value in args.library:
        name, separator, path = value.partition("=")
        if not separator or not re.fullmatch(r"[a-z][a-z0-9_-]*", name) or name in libraries:
            parser.error("each --library needs a distinct NAME=PATH; sqlite is reserved")
        libraries[name] = Path(path).resolve(strict=True)
    headers = {"sqlite": args.sqlite_header.resolve(), "frontend": args.frontend_header.resolve()}
    pin_path = ROOT / "dependencies/sqlite-oracle/pin.toml"
    pin = tomllib.loads(pin_path.read_text())
    header_text = headers["sqlite"].read_text()
    for macro, expected in [("SQLITE_VERSION", pin["version"]), ("SQLITE_SOURCE_ID", pin["source_id"])]:
        match = re.search(r'^#define\s+' + macro + r'\s+"([^"]+)"', header_text, re.M)
        if not match or match.group(1) != expected:
            parser.error(f"reference header does not match pinned {macro}")
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    declarations = {}
    inputs = {}
    for label, path in headers.items():
        ast = output / f"{label}-header.json"
        diagnostic = output / f"{label}-header.log"
        command = [args.clang, "-std=c11", "-x", "c", "-fsyntax-only", "-Xclang", "-ast-dump=json", str(path)]
        with ast.open("x") as out, diagnostic.open("x") as err:
            subprocess.run(command, stdout=out, stderr=err, check=True)
        declarations[label] = read_declarations(json.loads(ast.read_text()))
        inputs[label + "_header"] = {**identity(path), "ast": identity(ast), "diagnostic": identity(diagnostic), "command": command}
    exports = {}
    for label, path in libraries.items():
        command = [args.nm, "-D", "--defined-only", str(path)]
        text = subprocess.check_output(command, text=True)
        symbols = output / f"{label}-exports.txt"
        symbols.write_text(text)
        exports[label] = {}
        for line in text.splitlines():
            fields = line.split()
            if fields and fields[-1].startswith("sqlite3_"):
                exports[label][fields[-1]] = "function" if fields[-2].upper() in {"T", "W", "I"} else "global"
        inputs[label + "_library"] = {**identity(path), "symbols": identity(symbols), "command": command}
    source = args.frontend_source.resolve()
    stubs = panicking_stubs(source.read_text())
    names = set().union(*declarations.values(), *exports.values())
    rows = []
    for name in sorted(names):
        reference = declarations["sqlite"].get(name)
        frontend = declarations["frontend"].get(name)
        comparison = (
            "same" if reference and frontend and reference["canonical"] == frontend["canonical"]
            else "different" if reference and frontend
            else "missing_frontend_declaration" if reference else "not_in_sqlite_header"
        )
        row = {"name": name, "sqlite_declaration": reference["kind"] if reference else "",
               "frontend_declaration": frontend["kind"] if frontend else "",
               "comparison": comparison, "rust_stub": int(name in stubs),
               "sqlite_prototype": reference["type"] if reference else "",
               "frontend_prototype": frontend["type"] if frontend else ""}
        row.update({label + "_export": symbols.get(name, "") for label, symbols in exports.items()})
        rows.append(row)
    table = output / "symbols.tsv"
    with table.open("x", newline="") as stream:
        writer = csv.DictWriter(
            stream, fieldnames=list(rows[0]), delimiter="\t",
            quoting=csv.QUOTE_ALL, lineterminator="\n",
        )
        writer.writeheader()
        writer.writerows(rows)
    summary = {
        "declarations": {label: counts({name: entry["kind"] for name, entry in entries.items()}) for label, entries in declarations.items()},
        "exports": {label: counts(symbols) for label, symbols in exports.items()},
        "missing_reference_exports": {label: sorted(set(exports["sqlite"]) - set(symbols)) for label, symbols in exports.items() if label != "sqlite"},
        "different_declarations": [row["name"] for row in rows if row["comparison"] == "different"],
        "panicking_stubs": sorted(stubs),
    }
    result = {"sqlite_version": pin["version"], "pin": identity(pin_path), "inputs": inputs,
              "frontend_source": identity(source), "script": identity(Path(__file__)),
              "compiler": subprocess.check_output([args.clang, "--version"], text=True).splitlines()[0],
              "target": subprocess.check_output([args.clang, "-dumpmachine"], text=True).strip(),
              "inventory": identity(table), "summary": summary,
              "scope": "Declarations and dynamic exports only. Reference builds may omit optional header APIs. Native-only symbols can be private implementation details. Non-stub exports are not behavioral qualification; declaration differences are not automatically binary ABI failures."}
    (output / "inventory.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(summary, indent=2))


def identity(path):
    return {"path": str(path), "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}


def read_declarations(tree):
    aliases = {}
    declarations = {}

    def visit(node):
        kind, name = node.get("kind"), node.get("name", "")
        if kind == "TypedefDecl":
            aliases[name] = node["type"].get("desugaredQualType", node["type"]["qualType"])
        elif kind in {"FunctionDecl", "VarDecl"} and name.startswith("sqlite3_"):
            entry = {"kind": "function" if kind == "FunctionDecl" else "global", "type": node["type"]["qualType"]}
            if name in declarations and declarations[name] != entry:
                raise ValueError(f"inconsistent declarations for {name}")
            declarations[name] = entry
        for child in node.get("inner", []):
            visit(child)

    visit(tree)
    for entry in declarations.values():
        entry["canonical"] = canonical(entry["type"], aliases)
    return declarations


def canonical(text, aliases):
    for _ in range(20):
        parts, previous = [], None
        for token in re.findall(r"[A-Za-z_]\w*|[^A-Za-z_]+", text):
            if re.fullmatch(r"[A-Za-z_]\w*", token):
                parts.append(aliases.get(token, token) if previous not in {"struct", "enum", "union"} else token)
                previous = token
            else:
                parts.append(token)
        expanded = "".join(parts)
        if expanded == text:
            return " ".join(re.findall(r"[A-Za-z_]\w*|[0-9]+|[^\s]", text))
        text = expanded
    raise ValueError(f"recursive type aliases: {text}")


def panicking_stubs(text):
    functions = list(re.finditer(r'pub\s+(?:unsafe\s+)?extern\s+"C"\s+fn\s+(sqlite3_\w+)', text))
    names = set()
    for call in re.finditer(r"\bstub!\(\)", text):
        preceding = [function for function in functions if function.start() < call.start()]
        if not preceding:
            raise ValueError("stub call has no preceding public C function")
        names.add(preceding[-1].group(1))
    return names


def counts(symbols):
    return {kind: sum(value == kind for value in symbols.values()) for kind in ["function", "global"]}


if __name__ == "__main__":
    main()
