"""Build the pinned official driver without provisioning a database server."""

import fcntl
import os
from pathlib import Path
import shutil
import shlex
import subprocess
import tempfile

import c_headers
from sources import CACHE, C_DRIVER, driver_source, rows, verify_inventory

# Keep installations with different compiled-in codec support separate.
PREFIX = CACHE / f"libmongoc-{C_DRIVER['version']}-snappy-zlib-zstd"
PKG = "mongoc2"
TRACE_PREFIX = PREFIX.with_name(PREFIX.name + "-trace")


def env(*, trace=False):
    root = TRACE_PREFIX if trace else PREFIX
    return dict(os.environ, PKG_CONFIG_PATH=str(root / "lib/pkgconfig"),
                LD_LIBRARY_PATH=str(root / "lib"))


def check_version(*, trace=False):
    version = subprocess.check_output(["pkg-config", "--modversion", PKG], env=env(trace=trace), text=True)
    if version.strip() != C_DRIVER["version"]:
        raise RuntimeError(f"unexpected {PKG} version {version!r}")


def build(offline=False, *, trace=False):
    prefix = TRACE_PREFIX if trace else PREFIX
    CACHE.mkdir(exist_ok=True, parents=True)
    with (CACHE / "libmongoc.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        stamp = prefix / ".source-sha256"
        if stamp.exists() and stamp.read_text() == C_DRIVER["sha256"]:
            check_version(trace=trace)
            return
        with tempfile.TemporaryDirectory(dir=CACHE) as tmp:
            source = driver_source(tmp, offline)
            target = Path(tmp) / "build"
            if prefix.exists():
                shutil.rmtree(prefix)
            subprocess.run([
                "cmake", "-S", source, "-B", target, "-DCMAKE_BUILD_TYPE=Release",
                f"-DCMAKE_INSTALL_PREFIX={prefix}", "-DCMAKE_INSTALL_LIBDIR=lib",
                "-DENABLE_TRACING=" + ("ON" if trace else "OFF"),
                "-DENABLE_SHARED=ON", "-DENABLE_STATIC=OFF", "-DENABLE_TESTS=OFF",
                "-DENABLE_EXAMPLES=OFF", "-DENABLE_SASL=OFF", "-DENABLE_SSL=OPENSSL",
                "-DENABLE_CLIENT_SIDE_ENCRYPTION=OFF", "-DENABLE_ZSTD=ON",
                "-DENABLE_SNAPPY=ON", "-DENABLE_ZLIB=SYSTEM",
            ], check=True)
            subprocess.run(["cmake", "--build", target, "-j", "4"], check=True)
            subprocess.run(["cmake", "--install", target], check=True)
            check_version(trace=trace)
            stamp.write_text(C_DRIVER["sha256"])


def audit(prefix=PREFIX, environment=None):
    """Check types against the real public include and names against the shared library."""
    verify_inventory()
    environment = env() if environment is None else environment
    headers = rows("client")
    installed = prefix / "include" / ("mongoc-" + C_DRIVER["version"]) / "mongoc"
    wanted = {row["installed"] for row in headers}
    actual = {p.name for p in installed.glob("*.h")}
    if actual != wanted:
        raise ValueError(f"installed libmongoc header set changed: {sorted(actual ^ wanted)}")
    declarations = {r["name"]: r for r in rows("functions")}
    accessible = {key for h in headers if h["via"] is not None for key in h["exports"]}
    lines = ["#include <mongoc/mongoc.h>", "#include <stdio.h>", "#include <dlfcn.h>"]
    for name in sorted(accessible):
        record = declarations[name]
        # The compiler resolves typedefs and validates the entire function type.
        alias = "expected_" + name
        signature = record["prototype"].replace(name + "(", alias + "(", 1)
        lines.append(f"typedef {signature};")
        lines.append(f'_Static_assert(_Generic(&{name}, {alias} *: 1, default: 0), "{name}");')
        if name not in c_headers.DECLARATION_ONLY:
            # Force a direct relocation. An unresolved declaration must fail
            # this probe even if a similarly named dependency can be loaded.
            lines.append(f"{alias} *volatile address_{name} = &{name};")
    lines.extend(['int main(void) {', '    void *lib = dlopen("libmongoc2.so", RTLD_NOW | RTLD_LOCAL);',
                  '    if (!lib) return 2;'])
    for name in sorted(declarations):
        lines.append(f'    if (!dlsym(lib, "{name}")) puts("{name}");')
    lines.extend(['    dlclose(lib);', '    return 0;', '}'])
    def flags(kind):
        output = subprocess.check_output(["pkg-config", kind, PKG], env=environment, text=True)
        return shlex.split(output)

    with tempfile.TemporaryDirectory() as directory:
        probe = Path(directory) / "api"
        subprocess.run(["cc", "-std=c11", "-Werror", "-D_POSIX_C_SOURCE=200809L",
                        "-Wno-deprecated-declarations", *flags("--cflags"),
                        "-x", "c", "-", "-x", "none", *flags("--libs"), "-ldl", "-o", probe],
                       input="\n".join(lines), text=True, check=True, env=environment)
        unavailable = subprocess.check_output([probe], text=True, env=environment).splitlines()
    c_headers.verify_symbols(declarations, unavailable)
    return {"libmongoc": C_DRIVER["version"], "installedHeaders": len(actual),
            "typeChecked": len(accessible), "resolved": len(accessible) - len(unavailable),
            "linked": len(accessible - c_headers.DECLARATION_ONLY.keys()),
            "extraSymbols": sorted(declarations.keys() - accessible - set(unavailable)),
            "notInPublicInclude": sorted(declarations.keys() - accessible),
            "unavailable": unavailable}


if __name__ == "__main__":
    build()
