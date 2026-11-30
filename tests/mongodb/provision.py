#!/usr/bin/env python3
"""Provision pinned integration-test dependencies inside the build container."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import urllib.request


def artifact(cache, name, spec):
    destination = cache / f"{name}-{spec['version']}"
    stamp = destination / ".artifact-sha256"
    if stamp.exists() and stamp.read_text().strip() == spec["sha256"]:
        return destination
    archive = cache / f"{name}-{spec['version']}.archive"
    if not archive.exists() or hashlib.file_digest(archive.open("rb"), "sha256").hexdigest() != spec["sha256"]:
        temporary = archive.with_suffix(".download")
        print(f"Downloading pinned {name} {spec['version']}", flush=True)
        with urllib.request.urlopen(spec["url"], timeout=60) as source, temporary.open("wb") as target:
            shutil.copyfileobj(source, target)
        with temporary.open("rb") as source:
            if hashlib.file_digest(source, "sha256").hexdigest() != spec["sha256"]:
                raise RuntimeError(f"{name} artifact checksum mismatch")
        temporary.replace(archive)
    extraction = cache / f"{name}-{spec['version']}.extract"
    extraction.mkdir(exist_ok=True)
    with tarfile.open(archive) as tar:
        tar.extractall(extraction, filter="data")
    children = list(extraction.iterdir())
    if len(children) != 1 or not children[0].is_dir():
        raise RuntimeError(f"unexpected {name} archive layout")
    if destination.exists():
        shutil.rmtree(destination)
    children[0].rename(destination)
    extraction.rmdir()
    stamp.write_text(spec["sha256"] + "\n")
    return destination


def main():
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        raise RuntimeError("integration dependencies must be provisioned in a container")
    source = Path(__file__).resolve().parent
    cache = Path(os.environ["CARGO_TARGET_DIR"]) / "mongo-tools"
    cache.mkdir(parents=True, exist_ok=True)
    specs = json.loads((source / "reference.json").read_text())
    mongo = artifact(cache, "mongodb", specs["mongodb"])
    node = artifact(cache, "node", specs["node"])
    python = cache / "python" / "bin" / "python"
    if not python.exists():
        subprocess.run([sys.executable, "-m", "venv", "--without-pip", str(cache / "python")], check=True)
    subprocess.run([sys.executable, "-m", "pip", "--python", str(python), "install", "--disable-pip-version-check", "-r", str(source / "requirements.txt")], check=True)
    node_project = cache / "node-tests"
    node_project.mkdir(exist_ok=True)
    shutil.copy2(source / "package.json", node_project / "package.json")
    lockfile = source / "package-lock.json"
    if lockfile.exists():
        shutil.copy2(lockfile, node_project / "package-lock.json")
    environment = dict(os.environ, PATH=str(node / "bin") + os.pathsep + os.environ["PATH"])
    subprocess.run([str(node / "bin/npm"), "ci" if lockfile.exists() else "install", "--ignore-scripts", "--no-audit", "--no-fund"], cwd=node_project, env=environment, check=True)
    if not lockfile.exists():
        shutil.copy2(node_project / "package-lock.json", lockfile)
    paths = {"mongod": str(mongo / "bin/mongod"), "node": str(node / "bin/node"), "python": str(python), "node_project": str(node_project)}
    (cache / "paths.json").write_text(json.dumps(paths, indent=2) + "\n")
    print(json.dumps(paths), flush=True)


if __name__ == "__main__":
    main()
