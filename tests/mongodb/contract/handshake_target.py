"""Capture monitor and application handshakes on an isolated loopback client."""

from pathlib import Path
import subprocess
import sys

import client_frames
import sources


def observe(port, plan):
    from mongo80 import handshake_helpers
    from mongo80.terms import same_pattern
    if (type(port) is not int or not 0 < port < 65536
            or not any(same_pattern(plan, p) for p in handshake_helpers.histories())):
        raise ValueError("unreviewed handshake helper")
    step, = plan.steps
    arguments = []
    for wheel in sources.ORIGINS["poolObserver"]:
        local = sources.CACHE / "pool-events" / Path(wheel["url"]).name
        arguments.extend((str(local), wheel["sha256"]))
    with client_frames.observe(port, environment=True) as relay:
        child = subprocess.run([sys.executable, "-I", "-S", "-B", "-X", "utf8",
                                str(Path(__file__).with_name("handshake_child.py")),
                                str(relay.server_address[1]), *arguments],
                               env=step.request["variables"], timeout=15, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if child.returncode or child.stdout != b"hello\n":
        raise ValueError("isolated handshake helper did not complete hello")
    return {"hello": True, "initialHandshake": [
        {key: h[key] for key in ("environment", "clientBytes")} for h in relay.handshakes]}
