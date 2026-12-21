"""Compile the C adapter and exercise a history through private libmongoc clients."""

from pathlib import Path
import shlex
import subprocess
from urllib.parse import quote

import bsoncodec
import build_driver
import loss
from mongo80 import replica
from mongo80.terms import FreshPassword, Violation
from sources import HOME


class MalformedReply(ValueError):
    """The adapter stream failed while decoding a specific C call."""

    def __init__(self, index, reason):
        self.index = index
        super().__init__(f"malformed C adapter output for call {index}: {reason}")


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


def inputs(plan):
    """Resolve accounts made by this plan only. Never put credentials in argv."""
    passwords = {}
    for step in plan.steps:
        request = bsoncodec.prepare_request(step.request)
        if plan.profile in replica.TLS:
            if step.command == "createUser":
                cmd = request["command"]
                if type(step.request["command"].get("pwd")) is not FreshPassword:
                    raise ValueError("account must use a runtime input")
                passwords[request["database"], cmd["createUser"]] = cmd["pwd"]
            elif request["api"] == "mongoc_client_new_from_uri_with_error":
                key = request["authSource"], request["username"]
                if key not in passwords:
                    raise ValueError("unregistered test account")
                request = {**request, "password": passwords[key]}
        yield bsoncodec.encode(request)


def invoke(binary, port, plan, *, trust=None):
    steps = plan.steps
    retry = "true" if plan.retry_writes else "false"
    reads = "true" if plan.retry_reads else "false"
    direct = "false" if plan.profile == replica.ROUTER else "true"
    wait = 600 if any("client.unshard" in s.rules and s.command == "unshardCollection" for s in steps) else 10
    uri = (f"mongodb://127.0.0.1:{port}/?directConnection={direct}&retryWrites={retry}"
           f"&retryReads={reads}&serverSelectionTimeoutMS=5000&socketTimeoutMS={wait * 1000}")
    if (plan.profile in replica.TLS) != (trust is not None):
        raise ValueError("TLS configuration does not match the requested profile")
    if trust is not None:
        uri += "&tls=true&tlsCAFile=" + quote(str(trust), safe="")
    batch = b"".join(inputs(plan))
    try:
        result = subprocess.run([binary, uri], env=build_driver.env(), input=batch,
                                capture_output=True, timeout=wait + 25)
    except subprocess.TimeoutExpired as error:
        raise ValueError(f"libmongoc adapter did not respond within {wait + 25} seconds") from error
    if result.returncode:
        if trust or any(s.command in ("createUser", "updateUser", "usersInfo") for s in steps):
            raise ValueError(f"account adapter exited {result.returncode}")
        detail = result.stderr.decode(errors="replace")[-800:]
        raise ValueError(f"libmongoc adapter exited {result.returncode} {detail}")
    stream = bsoncodec.Reader(result.stdout)
    observations = []
    for index in range(1, len(steps) + 1):
        try:
            observations.append(stream.document())
        except (Violation, ValueError) as error:
            raise MalformedReply(index, error) from error
    if stream.pos != stream.end:
        raise ValueError("unexpected extra libmongoc output")
    return observations
