"""Single-threaded libmongoc command monitoring with callback-scoped values."""

from dataclasses import replace

from . import api_peer, stable, stable_client, writes
from .client import Call, Client, ClientHistory
from .terms import Bind, Contains, Kind, Long, Number, Ref, SameInteger, TextIncludes, ok, require


NEW = "mongoc_apm_callbacks_new"
FREE = "mongoc_apm_callbacks_destroy"
INSTALL = "mongoc_client_set_apm_callbacks"
PHASES = ("started", "succeeded", "failed")
HOOKS = tuple("mongoc_apm_set_command_" + phase + "_cb" for phase in PHASES)


def registration(api, **options):
    return Call(("client.apm_copy",), None, {"api": api, **options},
                Contains({"events": [], "success": True}, ("error",)))


def pair(event, i, reply, failure, index=0, *, peer_connection=None, scope=""):
    request_id = scope + (f"request{i}" if not index else f"request{i}_{index}")
    operation = scope + f"operation{i}"
    connection = Ref(scope + "connection", Kind.POSITIVE)
    server = Ref(scope + "server", Kind.POSITIVE)

    def phase(label):
        first = label == "started"
        fields = {"context": True, "command_name": event["name"], "database_name": event["database"],
                  "host": True, "service_id": None,
                  "request_id": Bind(request_id, Kind.INT64) if first else Ref(request_id),
                  "operation_id": Bind(operation, Kind.INT64) if first and not index else Ref(operation),
                  "server_id": Bind(server.name, server.kind) if first and not i and not index else server,
                  "server_connection_id_int64": (Bind(connection.name, connection.kind)
                                                 if first and not i and not index else connection)}
        if peer_connection is not None:
            require(type(peer_connection) is Long and peer_connection > 0, "known peer connection id")
            fields["server_connection_id_int64"] = peer_connection
        if first:
            fields["command"] = event["command"]
        else:
            fields.update(duration=Kind.COUNTER, reply=reply)
            if failure:
                fields["error"] = failure
        return {"phase": label, "calls": {"mongoc_apm_command_" + label + "_get_" + k: v
                                          for k, v in fields.items()}}

    return [phase("started"), phase("failed" if failure else "succeeded")]


def observe(call, i, reply, *, failure=None, rules=(), more=()):
    events = call.expect.fields["events"]
    require(not more or i and not failure, "continuation after a successful command")
    # Bind event ids before comparing the hello reply to the connection.
    callbacks = []
    for index, (event, response) in enumerate(zip(events, (reply, *more), strict=True)):
        callbacks.extend(pair(event, i, response, failure, index))
    fields = {"callbacks": callbacks, **call.expect.fields}
    if not i:
        require(call.command == "hello", "first operation identifies the monitored connection")
        fields["reply"] = reply
    return replace(call, request={**call.request, "observeApm": True},
                   rules=(*call.rules, "client.apm_pair", "client.apm_connection", *rules),
                   expect=replace(call.expect, fields=fields))


def start(config=None):
    setup = [stable_client.configure(config)] if config else []
    setup.extend(registration(api) for api in (NEW, *HOOKS, INSTALL, FREE))
    version = "client.api_declared" if config else "client.api_omitted"
    greeting = api_peer.command({"hello": 1}, config, (version,))
    setup.append(observe(greeting, 0, ok(connectionId=SameInteger(Ref("connection", Kind.POSITIVE)))))
    return setup


def history(strict):
    config = {"version": "1", "strict": True} if strict else None
    setup = start(config)
    version = "client.api_declared" if config else "client.api_omitted"
    ping = api_peer.command({"ping": 1}, config, ("client.api_ping", version))
    if strict:
        setup.append(observe(ping, 1, ok()))
        cmd = {"distinct": "apm", "key": "x"}
        message = TextIncludes(("command distinct is not in API Version 1",))
        error = Contains({"domain": "server", "code": 323, "message": message})
        rejection = stable.error("api.strict")
        call = api_peer.command(cmd, config, (version,))
        result = {**call.expect.fields, "success": False, "reply": rejection, "error": error}
        call = replace(call, expect=Contains(result))
        setup.append(observe(call, 2, rejection, failure=error, rules=("client.apm_rejection",)))
    else:
        c = Client("apm_writes")
        c.insert([{"_id": 1, "x": 7}])
        c.insert([{"_id": 1, "x": 9}])
        c.find({}, sort={"_id": 1})
        first, duplicate, read = (stable_client.annotate(call, config) for call in c.calls)
        setup.append(observe(first, 1, ok(n=Number(1, True))))
        issue = Contains({"ok": Number(1), "n": Number(0, True), "writeErrors": [writes.write_error(0, 11000)]})
        setup.append(observe(duplicate, 2, issue, rules=("client.apm_item_error",)))
        cursor = Contains({"id": Long(0), "ns": "contract." + c.collection,
                           "firstBatch": read.expect.fields["rows"]})
        setup.append(observe(read, 3, ok(cursor=cursor)))
    setup.append(registration(INSTALL, clear=True))
    cleared = replace(ping, rules=("client.apm_clear",),
                      request={**ping.request, "observeApm": True},
                      expect=Contains({**ping.expect.fields, "events": [], "callbacks": []}, ("error",)))
    return ClientHistory("driver-apm-" + ("strict" if strict else "writes"), (*setup, cleared))


def histories():
    return [history(False), history(True)]


def getters(step):
    for invocation in step.expect.fields.get("kmsCalls", ()):
        yield from invocation
    for event in step.expect.fields.get("oidcCallbacks", ()):
        yield from event["calls"]
    for event in step.expect.fields.get("discovery", ()):
        yield from event
    for entry in step.expect.fields.get("logs", ()):
        yield from entry["calls"]
    if "client.apm_pair" in step.rules:
        for event in step.expect.fields["callbacks"]:
            yield from event["calls"]
