"""Build the public Node add-on against the same pinned libmongocrypt as libmongoc."""

from pathlib import Path
import subprocess

import node_observer
import sources
import vault_build

PACKAGES = sources.ORIGINS["nodeEncryption"]


def identity():
    return [{k: row[k] for k in ("name", "version", "sha256")} for row in PACKAGES]


def prepare(binary, offline):
    root = binary.parent.parent
    fingerprint = vault_build.build(offline)
    for row in PACKAGES:
        url = row["url"]
        path = sources.obtain(sources.CACHE / "node-observer" / Path(url).name, url, row["sha256"], offline)
        node_observer.unpack(path, root, row)
    directory = root / "node_modules" / "mongodb-client-encryption"
    lib = str(vault_build.PREFIX / "lib")
    name = "build/Release/mongocrypt.node"
    (directory / name).parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["c++", "-std=c++17", "-fPIC", "-shared", "-O2", "-DNODE_GYP_MODULE_NAME=mongocrypt",
                    "-I../../include/node", "-I../node-addon-api", "-I" + str(vault_build.PREFIX / "include"),
                    "addon/mongocrypt.cc", "addon/openssl-crypto.cc", "-L" + lib, "-Wl,-rpath," + lib,
                    "-lmongocrypt", "-o", name], cwd=directory, check=True, timeout=120)
    script = "process.stdout.write(require('mongodb-client-encryption').MongoCrypt.libmongocryptVersion)"
    version = subprocess.check_output([binary, "-e", script], cwd=root, env={}, timeout=10).decode()
    if version != vault_build.LIB["version"]:
        raise ValueError("unexpected libmongocrypt version in Node observer")
    return {"nodeEncryption": identity(), "libmongocryptSHA256": fingerprint["libmongocryptSHA256"],
            "nodeEncryptionSHA256": sources.digest((directory / name).read_bytes())}
