"""Capture monitor and application handshakes on an isolated loopback client."""

import json
from pathlib import Path
import subprocess
import sys

import client_frames
import sources


def application(relay):
    if not relay.pings or len(set(map(id, relay.pings))) != len(relay.pings):
        raise ValueError("each ping must have a fresh application connection")
    baseline = relay.pings[0]["unchanged"]
    result = []
    for hello in relay.pings:
        client = hello["client"]
        result.append({"name": client["driver"]["name"], "version": client["driver"]["version"],
                       "platform": client["platform"].split("|"), "otherFieldsUnchanged": hello["unchanged"] == baseline,
                       "clientBytes": hello["clientBytes"]})
    return result


def _isolated(port, variables, data):
    arguments = []
    for wheel in sources.ORIGINS["poolObserver"]:
        local = sources.CACHE / "pool-events" / Path(wheel["url"]).name
        arguments.extend((str(local), wheel["sha256"]))
    child = subprocess.run([sys.executable, "-I", "-S", "-B", "-X", "utf8",
                            str(Path(__file__).with_name("handshake_child.py")),
                            str(port), *arguments],
                           env=variables, timeout=20, input=data,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if child.returncode:
        raise ValueError("isolated handshake helper failed")
    return child.stdout


def observe(port, plan):
    from mongo80 import handshake_helpers, metadata_updates, timeout_prose
    from mongo80.terms import same_pattern
    updates = plan.suite == metadata_updates.SUITE
    selection = plan.suite == timeout_prose.SELECTION
    programs = (timeout_prose.selection() if selection else
                metadata_updates.histories(sources.rows("handshake_updates")) if updates
                else handshake_helpers.histories())
    if (type(port) is not int or not 0 < port < 65536
            or not any(same_pattern(plan, p) for p in programs)):
        raise ValueError("unreviewed handshake helper")
    step, = plan.steps
    if selection:
        from pymongo import MongoClient
        from timeout_target import listener
        evidence = _isolated(port, {}, json.dumps(step.request).encode())
        with MongoClient("127.0.0.1", port, directConnection=True, event_listeners=[listener()],
                         serverSelectionTimeoutMS=6000, **step.request["options"]) as control:
            ping = control.admin.command("ping").get("ok") == 1
        return {**json.loads(evidence), "controlPing": ping}
    data = json.dumps(step.request).encode() if updates else b""
    with client_frames.observe(port, environment=not updates, updates=updates) as relay:
        output = _isolated(relay.server_address[1], {} if updates else step.request["variables"], data)
    if updates:
        return {**json.loads(output), "application": application(relay),
                "backpressure": [h["backpressure"] for h in relay.handshakes]}
    if output != b"hello\n":
        raise ValueError("isolated handshake helper did not complete hello")
    return {"hello": True, "initialHandshake": [
        {key: h[key] for key in ("environment", "clientBytes")} for h in relay.handshakes]}
