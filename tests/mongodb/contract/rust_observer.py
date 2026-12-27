"""Build and call the test-only Rust driver with a single private BSON input."""

import fcntl
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

import bsoncodec
import sources
import targets


VERSION = "3.11.0"
SOURCE = sources.HOME / "rust-observer"
INPUTS = ("Cargo.toml", "Cargo.lock", "src/main.rs")


def build_environment(target):
    env = {**os.environ, "CARGO_TARGET_DIR": str(target)}
    # mongodb_in_container.sh prepends the Mako native libraries only
    # on application runs. Neither belongs in the observer's Cargo inputs.
    native = sources.CACHE.parent / "mongo-native"
    private = {str(native / f"{package}-install/lib/pkgconfig") for package in ("pcre2", "icu")}
    search = [p for p in env.get("PKG_CONFIG_PATH", "").split(os.pathsep) if p and p not in private]
    if search:
        env["PKG_CONFIG_PATH"] = os.pathsep.join(search)
    else:
        env.pop("PKG_CONFIG_PATH", None)
    return env


def prepare(directory, offline):
    target = sources.CACHE / "rust-observer"
    target.mkdir(parents=True, exist_ok=True)
    command = ["cargo", "build", "--locked"]
    if offline:
        command.append("--offline")
    # A staged tree may have older timestamps than the previous build.
    # Give the local package fresh source files, reusing registry builds.
    with (target / "build.lock").open("a") as lock, tempfile.TemporaryDirectory() as work:
        fcntl.flock(lock, fcntl.LOCK_EX)
        root = Path(work)
        (root / "src").mkdir()
        for name in INPUTS:
            shutil.copyfile(SOURCE / name, root / name)
        subprocess.run(command, cwd=root, check=True, env=build_environment(target))
        return targets.freeze_executable(target / "debug/mako-spec-observer", Path(directory))


def invoke(binary, port, request):
    if not isinstance(binary, Path) or type(port) is not int or not 0 < port < 65536:
        raise ValueError("missing observer or invalid private port")
    # Send application fields only. Omit fault commands and expectations.
    payload = {k: request[k] for k in ("database", "collection", "operation", "arguments", "options")}
    if payload["operation"] == "queuedFind":
        opts = payload["options"]
        args = payload["arguments"]
        if (opts != {"maxPoolSize": 1, "retryReads": False}
                or type(opts["maxPoolSize"]) is not int or opts["retryReads"] is not False
                or type(args.get("inTransaction")) is not bool or set(args) != {"inTransaction", "first", "waiting"}
                or any(type(args[k]) is not dict for k in ("first", "waiting"))):
            raise ValueError("invalid waiting read")
    elif "maxPoolSize" in payload["options"] or "workers" in payload["arguments"]:
        if (payload["operation"] not in ("findOne", "insertOne")
                or type(payload["options"].get("maxPoolSize")) is not int
                or payload["options"]["maxPoolSize"] != 1
                or not isinstance(payload["arguments"].get("workers"), list)
                or len(payload["arguments"]["workers"]) != 2
                or not all(type(arg) is dict for arg in payload["arguments"]["workers"])):
            raise ValueError("invalid retry pool workers")
    elif payload["operation"] not in ("findOne", "listIndexNames", "dropIndexes"):
        raise ValueError("unsupported observer operation")
    try:
        result = subprocess.run([str(binary)], input=bsoncodec.encode({"port": port, **payload}),
                                capture_output=True, timeout=45, check=True,
                                env={**os.environ, "TOKIO_WORKER_THREADS": "2"})
    except (subprocess.TimeoutExpired, subprocess.CalledProcessError) as error:
        raise ValueError("public Rust helper did not finish cleanly") from error
    return bsoncodec.decode(result.stdout)
