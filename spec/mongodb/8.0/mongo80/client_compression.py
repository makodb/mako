"""A libmongoc URI copy, negotiated connection and cursor on a private standalone."""

from dataclasses import replace

from . import stable_client, wire_compression as wire
from .client import Call, Client, ClientHistory
from .terms import Contains, Elements, require
from .wire_compression import IDS

VIEW = "mongoc_client_get_uri"
COPY = "mongoc_uri_copy"
SET = "mongoc_uri_set_compressors"
GET = "mongoc_uri_get_compressors"
OPEN = "mongoc_client_new_from_uri"
APIS = frozenset((VIEW, COPY, SET, GET, OPEN))


def local(api, rule, arguments=None, **result):
    return Call(("client.uri_" + rule,), None, {"api": api, **(arguments or {})},
                Contains({"events": [], "success": True, **result}, ("error",)))


def trace(names, api, enabled=wire.ALL):
    # The pinned scanner selects legacy OP_QUERY when no API is declared
    # and the connection is direct. This behavior is release-specific.
    first = {"opcode": 2013 if api else 2004, "name": "hello" if api else "isMaster",
             "namespace": "admin" if api else "admin.$cmd", "helloOk": True, "backpressure": "2",
             "compression": list(names), "apiVersion": "1" if api else None,
             "declaration": {"apiVersion": "1"} if api else {}}
    common = wire.negotiate(names, enabled)
    codec = IDS[common[0]] if common else None
    commands = [{"name": command, "codec": codec} for command in ("insert", "find", "getMore")]
    return {"handshakes": Elements(first, minimum=1), "requests": commands}


def session(label, setting, api, profile=wire.DEFAULT):
    calls = [local(VIEW, "view"), local(COPY, "view")]

    def inspect(names, source="copy"):
        calls.append(local(GET, "names", {"source": source}, names=list(names)))

    def configure(value):
        entries = value.split(",") if value else []
        selected = [name for name in entries if name in IDS]
        require(len(selected) == len(set(selected)), "one entry per codec")
        calls.append(local(SET, "set", {"compressors": value}, warned=len(entries) != len(selected)))
        inspect(selected)
        return selected

    inspect([])
    configure("snappy,zstd,zlib")
    selected = configure(setting)
    inspect([], "original")
    calls.extend([local(OPEN, "create"), local(VIEW, "view")])
    configure(None if selected else "zlib")
    inspect(selected, "original")
    config = {"version": "1"} if api else None
    if config:
        calls.append(stable_client.configure(config))
    client = Client("codec_" + label)
    client.insert([{"_id": i, "payload": "sample" * 90} for i in range(3)], many=True)
    client.find({}, sort={"_id": 1}, batchSize=2)
    calls.extend(stable_client.annotate(call, config) for call in client.calls)
    last = calls[-1]
    transport = trace(selected, api, wire.SERVERS[profile])
    result = replace(last.expect, fields={**last.expect.fields, "transport": transport})
    rules = (*last.rules, "client.codec_hello", "client.codec_data")
    if profile != wire.DEFAULT:
        rules += ("client.codec_intersection",)
    calls[-1] = replace(last, expect=result, rules=rules)
    return ClientHistory("driver-" + client.name, tuple(calls), profile)


def histories():
    return [session("legacy_clear", "", False), session("api_clear", None, True),
            session("snappy", "snappy,zlib", False), session("zstd", "zstd,snappy,zlib", True),
            session("zlib", "zlib,unknown,zstd", False), session("unknown", "unknown", True)]


def extended():
    for profile in wire.SERVERS:
        for offer in wire.offers():
            for api in (False, True):
                label = ("api_" if api else "legacy_") + wire.label(profile, offer)
                yield session(label, ",".join(offer), api, profile)
