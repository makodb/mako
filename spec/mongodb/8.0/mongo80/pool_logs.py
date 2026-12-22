"""Supplement the C log checks with public connection IDs on a CMAP driver."""

from . import command_logs, heartbeat_outage, server_discovery, server_faults, topology_logs as journal
from .pool_events import Check, Program
from .terms import Advanced, Bind, Contains, Kind, Ref, ok, require

COMMAND = "client.pool_command_id"
HEARTBEAT = "client.pool_heartbeat_id"
FAILURE = "client.fault_heartbeat_id"
RULES = (COMMAND, HEARTBEAT, FAILURE)
IDENTIFIER = command_logs.ROOT + "driver-connection-id"
TOPOLOGIES = ("standalone", "replicaset", "sharded")


def command(index):
    require(type(index) is int and index in (0, 1), "published connection id command")
    name = "find" if index else "ping"
    req = {"database": "logging-tests", "collection": "logging-tests-collection",
           "initial": [{"_id": 1, "x": 11}], "component": "command"}
    if index:
        req["filter"] = {"$or": True}
    else:
        req["command"] = {"ping": 1}
    connection = Bind("checkedOut", Kind.POSITIVE)
    start = {"message": "Command started", "commandName": name, "databaseName": req["database"],
             "driverConnectionId": Ref(connection.name, Kind.INTEGER)}
    end = {"message": "Command failed" if index else "Command succeeded", "commandName": name,
           "driverConnectionId": Ref(connection.name, Kind.INTEGER)}
    expect = {"checkouts": [connection], "status": "serverError" if index else "success",
              "messages": [Contains(start), Contains(end)]}
    step = Check(name, req, (COMMAND,), expect)
    return Program("pool-command-log-" + name, (step,), "standalone", IDENTIFIER, index)


def primary(name, failed):
    require(name in TOPOLOGIES and type(failed) is bool, "published heartbeat topology")
    if failed:
        case, = [c for c in heartbeat_outage.CASES if c.suite == name]
        return case.compile()[0]
    return journal.successful(name)


def heartbeat(name, failed):
    c = primary(name, failed)
    wait, close = c.steps[-2:]
    index = 2 if failed else 1
    suite = journal.ROOT + name
    req = {"component": "topology", "ignore": close.request["ignoreMessages"],
           "prefix": close.request["prefixMessages"], "phase": wait.request["waitFor"],
           "count": wait.request["count"], "options": {}}
    rows = []
    for entry in close.expect.fields["logs"]:
        label = entry["calls"][journal.GET_MESSAGE]
        fields = {"message": label}
        if label in journal.HEARTBEATS:
            fields.update(driverConnectionId=Kind.INTEGER, awaited=Kind.BOOLEAN,
                          serverHost=Kind.NONEMPTY, serverPort=Kind.POSITIVE)
            if label != journal.START:
                fields["durationMS"] = Kind.NONNEGATIVE_NUMBER
            if label == journal.SUCCESS:
                fields.update(serverConnectionId=Kind.INTEGER, reply=ok())
            if label == journal.FAIL:
                fields.update(failure=Kind.NONEMPTY)
        rows.append(Contains(fields))
    profile = c.profile
    expect = {"messages": rows, "observed": True}
    if failed:
        native = server_discovery.compile_program(suite, index)
        profile = native.profile
        install, off = [s.request["command"] for s in native.steps if s.request.get("failPointControl")]
        require(off == server_faults.OFF, "disable heartbeat control")
        req.update(install=install, off=off, options={"appname": c.application})
        baseline = Bind("entries", Kind.NONNEGATIVE)
        expect.update(install=ok(count=baseline), off=ok(count=Advanced(Ref(baseline.name, baseline.kind))))
    step = Check("hello", req, (FAILURE if failed else HEARTBEAT,), expect)
    return Program("pool-log-" + req["phase"] + "-" + name, (step,), profile, suite, index)


def histories():
    return [command(0), command(1), *(heartbeat(name, False) for name in TOPOLOGIES)]


def installed():
    return [heartbeat(name, True) for name in TOPOLOGIES]
