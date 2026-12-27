"""Compare the observed greeting and ping codec with one private server connection's log."""

import json

from mongo80 import compression_ping as model
from mongo80.terms import Violation


def decompressed(lines, connection):
    if not isinstance(connection, int) or type(connection) is bool or connection <= 0:
        raise Violation("missing greeting connection number")
    seen, codecs = False, []
    for line in lines:
        doc = json.loads(line)
        if doc.get("ctx") != f"conn{connection}":
            continue
        seen = True
        if doc.get("id") == 22927:
            codecs.append(doc.get("attr", {}).get("compressor"))
    if not seen:
        raise Violation("no server log for the ping connection")
    return codecs


def observe(binary, deployment, plan):
    import client_frames
    import contract
    import driver

    if (plan.profile not in model.ENABLED or deployment.profile != plan.profile or
            deployment.target != "mongodb" or not contract.registered_compression(plan, "client")):
        raise ValueError("unregistered compression ping")
    with (deployment.data / "mongod.log").open("rb") as log:
        log.seek(0, 2)
        with client_frames.observe(deployment.port, ping=True) as relay:
            actual, = driver.invoke(binary, relay.server_address[1], plan)
        if len(relay.greetings) != 1:
            raise Violation("expected a single compression greeting")
        reply, = relay.greetings
        codecs = decompressed(log, reply.get("connectionId"))
    # Keep no log text or private endpoint information.
    actual["transport"] = {"handshakes": relay.handshakes, "requests": relay.requests,
                           "server": {k: reply[k] for k in ("compression",) if k in reply},
                           "decompressed": codecs}
    return [actual]
