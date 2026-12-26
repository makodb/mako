"""Pinned, private Java observer for optional driver surfaces."""

import json
import os
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import tarfile

import sources


PACKAGES = sources.ORIGINS["javaObserver"]
RUNTIME, COMPILER, *LIBRARIES = PACKAGES
VM = ("-Xmx96m", "-XX:ActiveProcessorCount=2", "-XX:+UseSerialGC", "-XX:-UsePerfData",
      "-Djava.net.preferIPv4Stack=true")


def identity():
    return [{k: row[k] for k in ("name", "version", "sha256")} for row in PACKAGES]


def unpack(archive, root):
    prefix = "jdk-" + RUNTIME["version"] + "-jre"
    with tarfile.open(archive, "r|gz") as source:
        for member in source:
            if member.isdir():
                continue
            rel = PurePosixPath(member.name).relative_to(prefix)
            if ".." in rel.parts or not rel.parts:
                raise ValueError("invalid Java archive path")
            if rel.parts[0] not in {"lib", "conf"} and str(rel) not in {"bin/java", "release"}:
                continue
            if not member.isfile():
                raise ValueError("expected a regular Java runtime file")
            path = root / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            with source.extractfile(member) as data, path.open("xb") as target:
                shutil.copyfileobj(data, target)
            if str(rel) == "bin/java":
                path.chmod(0o700)


def prepare(tools, offline):
    root = Path(tools).resolve() / "java-observer"
    root.mkdir()

    def obtain(row):
        url = row["url"]
        return sources.obtain(sources.CACHE / "java-observer" / Path(url).name, url, row["sha256"], offline)

    unpack(obtain(RUNTIME), root)
    binary = root / "bin/java"
    if RUNTIME["version"] not in subprocess.check_output(
            [binary, *VM, "--version"], env={}, timeout=10).decode():
        raise ValueError("unexpected Java runtime version")
    libs = root / "libs"
    libs.mkdir()
    for row in LIBRARIES:
        jar = obtain(row)
        shutil.copyfile(jar, libs / jar.name)
    cp = os.pathsep.join(map(str, sorted(libs.iterdir())))
    subprocess.run([binary, *VM, "-jar", obtain(COMPILER), "-21", "-proc:none", "-d", root,
                    "-cp", cp, sources.HOME / "TraceObserver.java", sources.HOME / "SocksObserver.java",
                    sources.HOME / "OriginObserver.java"],
                   cwd=root, env={}, check=True, timeout=45)
    return binary


def execute(binary, port, req, variables, *, socks=False, origin=False):
    if binary is None or type(port) is not int or not 0 < port < 65536:
        raise ValueError("missing private Java observer or endpoint")
    if not set(variables) <= {"OTEL_JAVA_INSTRUMENTATION_MONGODB_ENABLED",
                              "OTEL_JAVA_INSTRUMENTATION_MONGODB_QUERY_TEXT_MAX_LENGTH"}:
        raise ValueError("unreviewed Java environment")
    if origin and socks:
        raise ValueError("conflicting Java observers")
    observer = "OriginObserver" if origin else "SocksObserver" if socks else "TraceObserver"
    root = Path(binary).parent.parent
    result = subprocess.run([binary, *VM, "-cp", ".:libs/*", observer, str(port)],
                            input=json.dumps(req).encode(), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            env=variables, cwd=root, timeout=30)
    if result.returncode:
        raise ValueError("private Java observer failed with exit status " + str(result.returncode))
    return json.loads(result.stdout)
