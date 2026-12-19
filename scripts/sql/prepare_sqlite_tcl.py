"""Prepare the public SQLite Tcl sources and upstream testfixture once per pin."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[2]
PIN = tomllib.loads((ROOT / "dependencies/sqlite-oracle/pin.toml").read_text())


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def require_tcl():
    tclsh = shutil.which("tclsh8.6")
    if not tclsh:
        raise RuntimeError("install tcl8.6 and tcl8.6-dev in the SQL build container")
    config = os.environ.get("SQLITE_TCL_CONFIG")
    if not config:
        lib = subprocess.check_output(["pkg-config", "--variable=libdir", "tcl"], text=True)
        config = Path(lib.strip()) / "tcl8.6/tclConfig.sh"
    return Path(tclsh).resolve(), Path(config).resolve(strict=True)


def prepare(cache):
    cache.mkdir(parents=True, exist_ok=True)
    tclsh, config = require_tcl()
    archive = cache / "source.zip"
    if not archive.exists():
        with tempfile.NamedTemporaryFile(dir=cache, delete=False) as tmp:
            with urllib.request.urlopen(PIN["test_url"], timeout=90) as response:
                shutil.copyfileobj(response, tmp)
        if digest(Path(tmp.name)) != PIN["test_archive_sha256"]:
            raise RuntimeError("SQLite test archive checksum mismatch")
        Path(tmp.name).replace(archive)
    if digest(archive) != PIN["test_archive_sha256"]:
        raise RuntimeError(f"SQLite test archive checksum mismatch: {archive}")
    src = cache / PIN["test_directory"]
    build = cache / "stock"
    stamp = build / "identity.json"
    fixture = build / "testfixture"
    identity = {"archive": digest(archive), "tclsh": digest(tclsh), "config": digest(config)}
    if not stamp.exists():
        with zipfile.ZipFile(archive) as z:
            z.extractall(cache)
        for file in ("configure", "autosetup/autosetup-find-tclsh", "autosetup/autosetup-test-tclsh"):
            (src / file).chmod(0o755)
        build.mkdir(exist_ok=True)
        with (build / "build.log").open("w") as log:
            for cmd in ([src / "configure", "--with-tcl=" + str(config.parent),
                         "--with-tclsh=" + str(tclsh), "--disable-shared"],
                        ["make", "-j4", "testfixture"]):
                subprocess.run(cmd, cwd=build, stdout=log, stderr=subprocess.STDOUT, check=True)
        identity["fixture"] = digest(fixture)
        stamp.write_text(json.dumps(identity, indent=2) + "\n")
    if json.loads(stamp.read_text()) != {**identity, "fixture": digest(fixture)}:
        raise RuntimeError(f"testfixture build inputs changed, use a fresh cache: {cache}")
    # Check all test scripts and helpers, including any sourced indirectly.
    with zipfile.ZipFile(archive) as z:
        prefix = src.name + "/"
        for name in z.namelist():
            if name.startswith(prefix + "test/") or name in {
                prefix + "src/tclsqlite.c", prefix + "src/main.c", prefix + "src/test1.c", prefix + "manifest.uuid"
            }:
                if not name.endswith("/") and (cache / name).read_bytes() != z.read(name):
                    raise RuntimeError(f"SQLite test source changed: {name}")
    if (src / "manifest.uuid").read_text().strip() != PIN["source_id"].split()[-1]:
        raise RuntimeError("wrong SQLite source revision")
    return src, fixture, tclsh, config


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, required=True)
    print(*prepare(parser.parse_args().cache.resolve()), sep="\n")
