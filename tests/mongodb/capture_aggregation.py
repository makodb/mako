#!/usr/bin/env python3
"""Record reproducible command and cursor traces without starting a Mako server."""
import argparse
from hashlib import sha256
import importlib
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile

from bson import BSON

from aggregation_replay import capture_commands, capture_cursor_steps, capture_pipeline, capture_wire
from integration import client, process, wait_ready


def capture(trace, reference, path):
    """Write only repeatable ordered BSON, including errors and getMore boundaries."""
    records = trace(reference, client)
    if not records:
        raise RuntimeError(f"{path.stem} returned no cases")
    with path.open("x") as stream:
        for first, second in zip(records, trace(reference, client), strict=True):
            encoded = BSON.encode(first)
            if encoded != BSON.encode(second):
                raise RuntimeError(f"{path.stem} changed between captures at {first['case']}")
            stream.write(encoded.hex() + "\n")
    print(f"{path.stem} captured {len(records)} cases, SHA-256 {sha256(path.read_bytes()).hexdigest()}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record-only", action="store_true", help="skip the in-memory Rust comparison")
    parser.add_argument("suites", nargs="+", help="base name of a capture module such as fill or window")
    options = parser.parse_args()
    suites = list(dict.fromkeys(options.suites))
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        parser.error("reference capture requires a container")
    traces = {}
    for name in suites:
        module = Path(__file__).with_name(f"{name}_cases.py") if name.isidentifier() else None
        if not module or not module.is_file():
            parser.error(f"unknown capture suite {name}")
        source = importlib.import_module(module.stem)
        supported = (getattr(source, "capture_pipeline", None) is capture_pipeline
                     or getattr(source, "capture_cursor_steps", None) is capture_cursor_steps
                     or getattr(source, "capture_wire", None) is capture_wire
                     or getattr(source, "capture_commands", None) is capture_commands)
        if not supported or not callable(getattr(source, "capture", None)):
            parser.error(f"{name} does not define a replayable trace")
        traces[name] = source.capture

    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    pinned = json.loads(Path(__file__).with_name("compatibility.json").read_text())["reference_version"]
    destination = target / "mongodb-captures"
    destination.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination) as temporary:
        staging = Path(temporary)
        with tempfile.TemporaryDirectory(prefix="mongodb-reference-") as data:
            with socket.socket() as reservation:
                reservation.bind(("127.0.0.1", 0))
                port = reservation.getsockname()[1]
            reference = f"127.0.0.1:{port}"
            args = [paths["mongod"], "--dbpath", data, "--bind_ip", "127.0.0.1",
                    "--port", str(port), "--nounixsocket"]
            with (destination / "mongod.log").open("w") as log, process(
                    args, stdout=log, stderr=subprocess.STDOUT) as child:
                wait_ready(reference, child)
                with client(reference) as connection:
                    version = connection.server_info()["version"]
                if version != pinned:
                    raise RuntimeError(f"expected MongoDB {pinned}, got {version}")
                for name, trace in traces.items():
                    capture(trace, reference, staging / f"{name}.hex")

        fixtures = [staging / f"{name}.hex" for name in suites]
        # Replay this invocation's files, even if another capture finishes concurrently.
        status = 0
        if options.record_only:
            print("Reference only. Run replay to compare the recorded cases with Mako.", flush=True)
        else:
            status = subprocess.run(["bash", "scripts/test_mongodb.sh", "replay", *fixtures],
                                    check=False).returncode
        for path in fixtures:
            final = destination / path.name
            path.replace(final)
            print(f"Recorded {final}", flush=True)
        raise SystemExit(status)


if __name__ == "__main__":
    main()
