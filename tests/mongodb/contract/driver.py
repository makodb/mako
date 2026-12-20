"""Compile the C adapter and exercise a history through one libmongoc client."""

from pathlib import Path
import shlex
import subprocess

import bsoncodec
import build_driver
from sources import HOME


def compile_adapter(directory, offline):
    build_driver.build(offline)
    env = build_driver.env()
    flags = subprocess.check_output(
        ["pkg-config", "--cflags", "--libs", build_driver.PKG], env=env, text=True)
    binary = Path(directory) / "driver"
    subprocess.run([
        "cc", "-std=c11", "-D_POSIX_C_SOURCE=200809L", "-Wall", "-Wextra", "-Werror",
        HOME / "driver.c", HOME / "driver_bulk.c", HOME / "driver_session.c",
        "-o", binary, *shlex.split(flags),
    ], check=True, env=env)
    return binary


def observe(binary, port, steps):
    uri = (f"mongodb://127.0.0.1:{port}/?directConnection=true&retryWrites=false"
           "&retryReads=false&serverSelectionTimeoutMS=5000&socketTimeoutMS=10000")
    batch = b"".join(bsoncodec.encode(step.request) for step in steps)
    try:
        result = subprocess.run([binary, uri], env=build_driver.env(), input=batch,
                                capture_output=True, timeout=35)
    except subprocess.TimeoutExpired as error:
        raise ValueError("libmongoc adapter did not respond within 35 seconds") from error
    if result.returncode:
        detail = result.stderr.decode(errors="replace")[-800:]
        raise ValueError(f"libmongoc adapter exited {result.returncode} {detail}")
    stream = bsoncodec.Reader(result.stdout)
    observations = [stream.document() for _ in steps]
    if stream.pos != stream.end:
        raise ValueError("unexpected extra libmongoc output")
    return observations
