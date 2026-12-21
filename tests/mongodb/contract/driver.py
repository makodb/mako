"""Compile the C adapter and exercise a history through one libmongoc client."""

from pathlib import Path
import shlex
import subprocess

import bsoncodec
import build_driver
import loss
from mongo80.terms import Violation
from sources import HOME


def compile_adapter(directory, offline):
    build_driver.build(offline)
    env = build_driver.env()
    flags = subprocess.check_output(
        ["pkg-config", "--cflags", "--libs", build_driver.PKG], env=env, text=True)
    binary = Path(directory) / "driver"
    subprocess.run([
        "cc", "-std=c11", "-D_POSIX_C_SOURCE=200809L", "-Wall", "-Wextra", "-Werror",
        HOME / "driver.c", HOME / "driver_bulk.c", HOME / "driver_session.c", HOME / "driver_stream.c",
        HOME / "driver_cursor.c", HOME / "driver_catalog.c", "-o", binary, *shlex.split(flags),
    ], check=True, env=env)
    return binary


def observe(binary, port, plan):
    drops = [(i, s.request["dropReply"]) for i, s in enumerate(plan.steps) if "dropReply" in s.request]
    if not drops:
        return invoke(binary, port, plan)
    [(index, name)] = drops
    with loss.discard_first(port, name) as relay:
        observations = invoke(binary, relay.server_address[1], plan)
    if relay.discarded is not None:
        observations[index]["interruptedReply"] = relay.discarded
    return observations


def invoke(binary, port, plan):
    steps = plan.steps
    retry = "true" if plan.retry_writes else "false"
    reads = "true" if plan.retry_reads else "false"
    uri = (f"mongodb://127.0.0.1:{port}/?directConnection=true&retryWrites={retry}"
           f"&retryReads={reads}&serverSelectionTimeoutMS=5000&socketTimeoutMS=10000")
    batch = b"".join(bsoncodec.encode(bsoncodec.prepare_request(step.request)) for step in steps)
    try:
        result = subprocess.run([binary, uri], env=build_driver.env(), input=batch,
                                capture_output=True, timeout=35)
    except subprocess.TimeoutExpired as error:
        raise ValueError("libmongoc adapter did not respond within 35 seconds") from error
    if result.returncode:
        if any(s.command in ("createUser", "updateUser", "usersInfo") for s in steps):
            raise ValueError(f"account adapter exited {result.returncode}")
        detail = result.stderr.decode(errors="replace")[-800:]
        raise ValueError(f"libmongoc adapter exited {result.returncode} {detail}")
    stream = bsoncodec.Reader(result.stdout)
    try:
        observations = [stream.document() for _ in steps]
    except Violation as error:
        raise ValueError(f"malformed C adapter output: {error}") from error
    if stream.pos != stream.end:
        raise ValueError("unexpected extra libmongoc output")
    return observations
