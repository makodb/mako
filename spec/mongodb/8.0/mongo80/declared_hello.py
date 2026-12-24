"""BSON field types on the initial and subsequent hello commands."""

from dataclasses import replace

from . import hello_fields
from .operator_trials import WIRE, failure
from .option_pairs import malformed, monitored
from .terms import Bind, Contains, History, IfPresent, Kind, Long, Number, ObjectId, SameInteger, Step, ok


SUITE = "declaration-hello"
PREFIX = "typed_hello_"
TOPOLOGY = {"topologyVersion": {"processId": ObjectId(bytes(12)), "counter": Long(0)}, "maxAwaitTimeMS": Long(0)}
INTERNAL = {"internalClient": hello_fields.RANGE}
CASES = {
    "compression": {"compression": []}, "forShell": {"forShell": True},
    "hangUpOnStepDown": {"hangUpOnStepDown": False}, "helloOk": {"helloOk": True},
    "hostInfo": {"hostInfo": "localhost"},
    "loadBalanced": {"loadBalanced": False}, "saslSupportedMechs": {"saslSupportedMechs": "test.absent"},
    **{key: TOPOLOGY for key in ("topologyVersion", "topologyVersion.processId",
                                "topologyVersion.counter", "maxAwaitTimeMS")},
    **{key: INTERNAL for key in ("internalClient", "internalClient.minWireVersion",
                                "internalClient.maxWireVersion")},
}


def command(options, *, driver, repeat=False):
    body = {"hello": 1, **options, "$db": "admin"}
    connection = Kind.POSITIVE
    if not driver:
        identity = hello_fields.IDENTITY
        connection = SameInteger(identity) if repeat else Bind(identity.name, identity.kind)
    version = Contains({"processId": Kind.OBJECT_ID, "counter": Kind.INT64})
    extra = {}
    if "saslSupportedMechs" in options:
        extra["saslSupportedMechs"] = IfPresent([])
    if "helloOk" in options:
        extra["helloOk"] = IfPresent(True)
    reply = ok(connectionId=connection, isWritablePrimary=True, maxWireVersion=Number(25, True),
               topologyVersion=version, **extra)
    return Step((*WIRE, "declaration.hello_control"), body, reply)


def invalid(control, path):
    body = control.request
    yield malformed(body, path)
    if path == "compression":
        yield {**body, "compression": ["zlib", 1]}
    if path == "topologyVersion.counter":
        yield {**body, "topologyVersion": {**body["topologyVersion"], "counter": 0}}


def histories(*, driver):
    for path, options in CASES.items():
        if driver and "internalClient" in options:
            # The C driver has already completed the connection handshake.
            continue
        control = command(options, driver=driver)
        steps = [control]
        for request in invalid(control, path):
            error = Step((*WIRE, "declaration.hello_type"), request, failure(None))
            if path == "saslSupportedMechs":
                error = replace(error, invalid_type=path)
            steps.append(error)
            steps.append(command({}, driver=driver, repeat=True))
        raw = History(PREFIX + path.replace(".", "_"), tuple(steps))
        yield monitored(raw, "client.declared_hello") if driver else raw
