"""Pinned secondary observer for public timeout options absent from the C API."""

import json
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import tarfile

import sources


PACKAGES = sources.ORIGINS["nodeObserver"]


def identity():
    return [{k: row[k] for k in ("name", "version", "sha256")} for row in PACKAGES]


def unpack(archive, root, row):
    name = row["name"]
    runtime = name == "node"
    if not runtime and not re.fullmatch(r"(?:@[a-z0-9-]+/)?[a-z0-9-]+", name):
        raise ValueError("invalid observer dependency name")
    base = root if runtime else root / "node_modules" / name
    prefix = "node-v" + row["version"] + "-linux-x64" if runtime else "package"
    with tarfile.open(archive, "r|*") as source:
        for member in source:
            if member.isdir():
                continue
            relative = PurePosixPath(member.name).relative_to(prefix)
            if ".." in relative.parts or not relative.parts:
                raise ValueError("invalid observer package path")
            if runtime and str(relative) != "bin/node" and not str(relative).startswith("include/node/"):
                continue
            if not member.isfile():
                raise ValueError("expected regular package file")
            path = base / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            with source.extractfile(member) as data, path.open("xb") as target:
                shutil.copyfileobj(data, target)
            if runtime and str(relative) == "bin/node":
                path.chmod(0o700)
    if not runtime:
        manifest = json.loads((base / "package.json").read_text())
        if (manifest["name"], manifest["version"]) != (name, row["version"]):
            raise ValueError("wrong observer package identity")


def prepare(tools, offline):
    root = Path(tools) / "node-observer"
    root.mkdir()
    for row in PACKAGES:
        url = row["url"]
        archive = sources.obtain(sources.CACHE / "node-observer" / Path(url).name, url, row["sha256"], offline)
        unpack(archive, root, row)
    binary = root / "bin" / "node"
    expected = next(p["version"] for p in PACKAGES if p["name"] == "node")
    if subprocess.check_output([binary, "--version"], env={}, timeout=10).decode().strip() != "v" + expected:
        raise ValueError("wrong Node runtime version")
    return binary


def execute(binary, ports, req):
    if binary is None or type(ports) is not tuple or len(ports) not in (1, 2) or any(
            type(p) is not int or not 0 < p < 65536 for p in ports):
        raise ValueError("missing private Node observer or endpoint")
    if req.get("searchHelper"):
        script = sources.HOME / "search_helper_observer.cjs"
    elif req.get("logicalEnd"):
        script = sources.HOME / "logical_end_observer.cjs"
    elif req.get("sessionBudget"):
        script = sources.HOME / "session_budget_observer.cjs"
    elif req.get("budgetScope"):
        script = sources.HOME / "budget_observer.cjs"
    elif req.get("catalogDeadline"):
        script = sources.HOME / "catalog_observer.cjs"
    else:
        script = sources.HOME / ("command_observer.cjs" if req.get("genericCommand") else "timeout_observer.cjs")
    options = {"port": ports[0], "direct": len(ports) == 1, "request": req}
    root = Path(binary).parent.parent
    with script.open("rb") as program:
        result = subprocess.run([binary, "-e", program.read()], input=json.dumps(options).encode(),
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                env={"HOME": str(root)}, cwd=root, timeout=30)
    if result.returncode:
        raise ValueError(f"private Node observer {script.name} failed: " + result.stderr.decode(errors="replace")[:160])
    return json.loads(result.stdout)
