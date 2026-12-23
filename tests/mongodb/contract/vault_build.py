"""Isolated build of the pinned C driver with explicit encryption enabled."""

import fcntl
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

import sources


LIB = sources.ORIGINS["libmongocrypt"]
MCD = sources.C_DRIVER
ROOT = sources.CACHE / "explicit"
PREFIX = ROOT / f"libmongoc-{MCD['version']}-libmongocrypt-{LIB['version']}"
ADAPTER = "driver-encryption"
LIBRARIES = {"vaultLibmongoc": "libmongoc2.so", "vaultLibbson": "libbson2.so", "libmongocrypt": "libmongocrypt.so"}


def env():
    return dict(os.environ, PKG_CONFIG_PATH=str(PREFIX / "lib/pkgconfig"), LD_LIBRARY_PATH=str(PREFIX / "lib"))


def identities():
    return {key + "SHA256": hashlib.sha256((PREFIX / "lib" / lib).read_bytes()).hexdigest()
            for key, lib in LIBRARIES.items()}


def check():
    for package, expected in (("mongoc2", MCD), ("libmongocrypt", LIB)):
        version = subprocess.check_output(["pkg-config", "--modversion", package], text=True, env=env())
        if version.strip() != expected["version"]:
            raise ValueError("unexpected version of " + package)
    return identities()


def build(offline):
    ROOT.mkdir(parents=True, exist_ok=True)
    with (ROOT / "build.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        stamp = PREFIX / ".build-sources"
        inputs = [MCD["sha256"], LIB["sha256"], sources.digest(Path(__file__).read_bytes())]
        if stamp.is_file() and stamp.read_text().splitlines() == inputs:
            return check()
        name = "libmongocrypt-" + LIB["version"]
        archive = sources.obtain(ROOT / (name + ".tar.gz"), LIB["url"], LIB["sha256"], offline)
        with tempfile.TemporaryDirectory(dir=ROOT) as tmp:
            source = sources.driver_source(tmp, offline)
            with tarfile.open(archive) as tar:
                tar.extractall(tmp, filter="data")
            if PREFIX.exists():
                shutil.rmtree(PREFIX)
            common = ["-DCMAKE_BUILD_TYPE=Release", f"-DCMAKE_INSTALL_PREFIX={PREFIX}",
                      "-DCMAKE_INSTALL_LIBDIR=lib", "-DENABLE_STATIC=OFF"]
            for src, directory, options, targets in (
                    (Path(tmp) / name, "crypt", ["-DBUILD_VERSION=" + LIB["version"], "-DENABLE_ONLINE_TESTS=OFF",
                                                f"-DMONGOCRYPT_MONGOC_DIR={source}"],
                     ["--target", "mongocrypt", "kms_message"]),
                    (source, "client", [f"-DCMAKE_PREFIX_PATH={PREFIX}", "-DENABLE_CLIENT_SIDE_ENCRYPTION=ON",
                                        "-DENABLE_SHARED=ON", "-DENABLE_TESTS=OFF", "-DENABLE_EXAMPLES=OFF",
                                        "-DENABLE_SASL=OFF", "-DENABLE_SSL=OPENSSL", "-DENABLE_ZSTD=ON",
                                        "-DENABLE_SNAPPY=ON", "-DENABLE_ZLIB=SYSTEM"], [])):
                dest = Path(tmp) / directory
                subprocess.run(["cmake", "-S", src, "-B", dest, *common, *options], check=True)
                subprocess.run(["cmake", "--build", dest, *targets, "-j", "4"], check=True)
                subprocess.run(["cmake", "--install", dest], check=True)
        binaries = check()
        stamp.write_text("\n".join(inputs) + "\n")
        return binaries
