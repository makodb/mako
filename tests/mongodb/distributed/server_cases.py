"""Selected MongoDB release scripts, run byte-for-byte in separate mongosh processes."""

import os
from pathlib import Path
import subprocess
import tempfile

import shell_client
import sources

INDEX = "index/index_arr1.js"
FILES = {
    "query/array/array_match1.js": "c975cbbcfa1453fb76f91c7b4867d60101ccd4f0d1d75764c6c09d7037922186",
    "write/update/update_arraymatch1.js": "e91f486141c71eb381555c005b1f790e55a4799725f426067432621615fe36be",
    "write/update/update_arraymatch4.js": "a8c63d6dcacd51ef48b2a2b18e5480ba34ee0b33248acb282efc36bdc3856615",
    "write/update/update_arraymatch8.js": "c92f1e1d7b4f783b834ae0a77777abea6b1608962ed02ebdd7d2c2bb16cb9bb3",
    INDEX: "c1f655624ddbd9754fc231ddf512dde75732771245adb914ddc7922ca71fb633",
}

# Mongosh supplies Node's callable assert, but lacks the legacy shell's eq.
# For the selected integers, strings, arrays and documents, compare canonical
# Extended JSON, retaining field order and BSON types across JavaScript realms.
PROGRAM = """
const canonical = value => EJSON.stringify(value, {relaxed: false});
assert.eq = (a, b, message) => assert.strictEqual(canonical(a), canonical(b), message);
load(process.env.UPSTREAM_TEST);
print('UPSTREAM_FILE_COMPLETED');
"""


def prepare(directory, offline):
    release = sources.ORIGINS["release"]
    checkout = sources.CACHE / "source" / f"mongo-r{release['version']}-interface"
    paths = {}
    for name, sha in FILES.items():
        relative = "jstests/core/" + name
        path = checkout / relative
        if not path.exists():
            path = sources.CACHE / "distributed-server" / release["revision"] / relative
            url = f"https://raw.githubusercontent.com/{release['repository']}/{release['revision']}/{relative}"
            sources.obtain(path, url, sha, offline)
        data = path.read_bytes()
        if sources.digest(data) != sha:
            raise ValueError(f"changed MongoDB release file {relative}")
        paths[name] = directory / Path(name).name
        paths[name].write_bytes(data)
    return shell_client.prepare(directory, offline), paths


def execute(binary, name, path, uri):
    with tempfile.TemporaryDirectory() as home:
        env = {"HOME": home, "PATH": os.defpath, "DO_NOT_TRACK": "1", "MONGOSH_DISABLE_TELEMETRY": "1",
               "UPSTREAM_TEST": str(path)}
        result = subprocess.run([binary, "--norc", "--quiet", uri, "--eval", PROGRAM],
                                env=env, cwd=home, text=True, capture_output=True, timeout=60)
        if result.returncode or result.stdout.splitlines().count("UPSTREAM_FILE_COMPLETED") != 1:
            raise RuntimeError(f"{name} failed\n{result.stdout[-500:]}\n{result.stderr[-500:]}")
        print(f"jstests/core/{name} passed", flush=True)
        return {"file": "jstests/core/" + name, "sha256": FILES[name], "status": "pass"}
