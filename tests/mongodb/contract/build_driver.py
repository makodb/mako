"""Build the pinned official driver without provisioning a database server."""

import fcntl
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from sources import CACHE, C_DRIVER, driver_source

# Keep installations with different compiled-in codec support separate.
PREFIX = CACHE / f"libmongoc-{C_DRIVER['version']}-snappy-zlib-zstd"
PKG = "mongoc2"


def env():
    return dict(os.environ, PKG_CONFIG_PATH=str(PREFIX / "lib/pkgconfig"),
                LD_LIBRARY_PATH=str(PREFIX / "lib"))


def check_version():
    version = subprocess.check_output(["pkg-config", "--modversion", PKG], env=env(), text=True)
    if version.strip() != C_DRIVER["version"]:
        raise RuntimeError(f"unexpected {PKG} version {version!r}")


def build(offline=False):
    CACHE.mkdir(exist_ok=True, parents=True)
    with (CACHE / "libmongoc.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        stamp = PREFIX / ".source-sha256"
        if stamp.exists() and stamp.read_text() == C_DRIVER["sha256"]:
            check_version()
            return
        with tempfile.TemporaryDirectory(dir=CACHE) as tmp:
            source = driver_source(tmp, offline)
            target = Path(tmp) / "build"
            if PREFIX.exists():
                shutil.rmtree(PREFIX)
            subprocess.run([
                "cmake", "-S", source, "-B", target, "-DCMAKE_BUILD_TYPE=Release",
                f"-DCMAKE_INSTALL_PREFIX={PREFIX}", "-DCMAKE_INSTALL_LIBDIR=lib",
                "-DENABLE_SHARED=ON", "-DENABLE_STATIC=OFF", "-DENABLE_TESTS=OFF",
                "-DENABLE_EXAMPLES=OFF", "-DENABLE_SASL=OFF", "-DENABLE_SSL=OPENSSL",
                "-DENABLE_CLIENT_SIDE_ENCRYPTION=OFF", "-DENABLE_ZSTD=ON",
                "-DENABLE_SNAPPY=ON", "-DENABLE_ZLIB=SYSTEM",
            ], check=True)
            subprocess.run(["cmake", "--build", target, "-j", "4"], check=True)
            subprocess.run(["cmake", "--install", target], check=True)
            check_version()
            stamp.write_text(C_DRIVER["sha256"])


if __name__ == "__main__":
    build()
