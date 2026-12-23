"""Read-only diagnostics for an ordinary unauthenticated standalone connection."""

from .client import simple_commands
from .terms import Bind, CommandList, Contains, Elements, History, IfPresent, Kind, Number, Ref, Step
from .terms import SourceReview, VersionString, fail, ok, require


def diagnostic(request):
    command = next(iter(request))
    require(type(request[command]) is int and request[command] == 1, "unit command argument")
    rules = ["wire.frame", "wire.body"]
    if command == "connectionStatus":
        flag = request.get("showPrivileges", False)
        require(type(flag) is bool and set(request) <= {command, "showPrivileges"}, "boolean privilege flag")
        fields = {"authenticatedUsers": [], "authenticatedUserRoles": []}
        rules.append("diagnostic.connection")
        if flag:
            entry = Contains({"resource": Kind.DOCUMENT, "actions": Elements(Kind.NONEMPTY)})
            fields["authenticatedUserPrivileges"] = Elements(entry)
            rules.append("diagnostic.privileges")
        auth = Contains(fields, () if flag else ("authenticatedUserPrivileges",))
        reply = ok(authInfo=auth)
    elif command == "connPoolStats":
        require(len(request) == 1, "no pool options")
        rules.append("diagnostic.pools")
        # Only the shape is informative outside a sharded cluster.
        counters = {name: Kind.NONNEGATIVE for name in
                    ("totalInUse", "totalAvailable", "totalCreated", "totalLeased", "totalRefreshing")}
        reply = ok(pools=Kind.DOCUMENT, hosts=Kind.DOCUMENT, **counters)
    elif command == "hostInfo":
        require(len(request) == 1, "no hostInfo arguments")
        rules.append("diagnostic.host")
        system = Contains({"currentTime": Kind.WALL_TIME, "hostname": Kind.NONEMPTY,
                           "cpuAddrSize": Kind.ADDRESS_BITS, "numCores": Kind.POSITIVE,
                           "numCoresAvailableToProcess": Kind.POSITIVE, "cpuArch": Kind.NONEMPTY,
                           "numPhysicalCores": Kind.POSITIVE, "numCpuSockets": Kind.POSITIVE,
                           "numNumaNodes": Kind.POSITIVE,
                           "memSizeMB": Kind.POSITIVE, "memLimitMB": IfPresent(Kind.NONNEGATIVE),
                           "numaEnabled": Kind.BOOLEAN})
        os = Contains({"type": Kind.NONEMPTY, "name": IfPresent(Kind.STRING), "version": IfPresent(Kind.STRING)})
        reply = ok(system=system, os=os, extra=IfPresent(Kind.DOCUMENT))
    elif command == "getCmdLineOpts":
        require(len(request) == 1, "no getCmdLineOpts arguments")
        rules.append("diagnostic.startup")
        reply = ok(argv=Elements(Kind.STRING, 1), parsed=Kind.DOCUMENT)
    elif command == "buildInfo":
        require(len(request) == 1, "build summary without options")
        rules.append("diagnostic.build")
        version = [Number(8, True), Number(0, True), Bind("buildPatch", Kind.NONNEGATIVE), Kind.INTEGER]
        reply = ok(versionArray=version, version=VersionString(Ref("buildPatch")),
                   gitVersion=Kind.NONEMPTY, bits=Kind.POSITIVE, debug=Kind.BOOLEAN,
                   maxBsonObjectSize=Number(16 * 1024 * 1024, True),
                   storageEngines=Elements(Kind.NONEMPTY, 1), modules=IfPresent(Elements(Kind.NONEMPTY)),
                   javascriptEngine=IfPresent(Kind.STRING), openssl=IfPresent(Kind.DOCUMENT))
    else:
        require(command == "listCommands" and len(request) == 1, "unsupported diagnostic")
        rules.append("diagnostic.commands")
        reply = CommandList(("listCommands", "buildInfo", "connectionStatus", "ping", "hello", "find",
                             "aggregate", "getMore", "killCursors", "insert", "delete", "update"))
    return Step(tuple(rules), {**request, "$db": "admin"}, reply)


def histories():
    yield History("diagnostic_pools", (diagnostic({"connPoolStats": 1}),))
    yield History("diagnostic_host", (diagnostic({"hostInfo": 1}),))
    yield History("diagnostic_startup", (diagnostic({"getCmdLineOpts": 1}),))
    yield History("diagnostic_build", (diagnostic({"buildInfo": 1}),))
    yield History("diagnostic_commands", (diagnostic({"listCommands": 1}),))
    yield History("diagnostic_connection", tuple(diagnostic({"connectionStatus": 1, **opt}) for opt in
                  ({}, {"showPrivileges": True}, {"showPrivileges": False}, {})))


def invalid():
    valid = diagnostic({"hostInfo": 1})
    # The release authorization matrix lists the same privilege on
    # admin and two ordinary databases. Keep the manual reading separate.
    probe = Step(("wire.frame", "wire.body", "diagnostic.host_reply"), {"hostInfo": 1, "$db": "contract"},
                 valid.expect, review=SourceReview("diagnostic.host_scope", fail()))
    yield History("diagnostic_host_scope", (probe, valid))


def clients():
    for history in histories():
        yield simple_commands(history.name, "client.simple", history.steps)
