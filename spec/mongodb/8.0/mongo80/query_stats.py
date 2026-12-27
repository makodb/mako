"""Documented restrictions on an unsupported, deployment-dependent stage."""

from .client import ClientHistory
from .secure import Access, SHA256
from .terms import Binary, Contains, FreshPassword, GrantedActions, History, Step, fail, ok

ACTIONS = ("queryStatsRead", "queryStatsReadTransformed")
STAGE = {"$queryStats": {}}
WIRE = ("wire.frame", "wire.body")


def command(collection=1, stages=(STAGE,)):
    return {"aggregate": collection, "pipeline": list(stages), "cursor": {}}


def histories():
    invalid = (
        ("database", "contract", command()),
        ("collection", "admin", command("test")),
        ("position", "admin", command(stages=[{"$documents": [{"x": 1}]}, STAGE])),
        ("incomplete", "admin", command(stages=[{"$queryStats": {"transformIdentifiers": {}}}])),
    )
    for label, db, request in invalid:
        key = "stats.transform" if label == "incomplete" else "stats.placement"
        yield History("query_stats_" + label, (Step((*WIRE, key), {**request, "$db": db}, fail()),))

    who = {"role": "clusterMonitor", "db": "admin"}
    cmd = {"rolesInfo": who, "showPrivileges": True, "$db": "admin"}
    monitor = Contains({**who, "isBuiltin": True, "inheritedPrivileges": GrantedActions(ACTIONS)})
    yield History("query_stats_monitor", (Step((*WIRE, "stats.monitor"), cmd, ok(roles=[monitor])),))


def access():
    a = Access()
    a.bootstrap()
    who = {"role": "clusterMonitor", "db": "admin"}
    limited = {"role": "statsOnly", "db": "admin"}
    read = [{"resource": {"cluster": True}, "actions": [ACTIONS[0]]}]
    a.send("client.stats_limited", "admin",
           {"createRole": limited["role"], "roles": [], "privileges": read}, ok())
    users = (("empty", [], []), ("metrics", [who], GrantedActions(ACTIONS)), ("basic", [limited], read))
    for name, roles, _ in users:
        a.send("client.stats_roles", "admin", {"createUser": name, "roles": roles, "pwd": FreshPassword(),
               "mechanisms": [SHA256]}, ok())
    for name, roles, privileges in users:
        a.login("admin", name)
        info = Contains({"authenticatedUsers": [{"user": name, "db": "admin"}],
                         "authenticatedUserRoles": roles,
                         "authenticatedUserPrivileges": privileges})
        a.send("client.stats_grants", "admin", {"connectionStatus": 1, "showPrivileges": True},
               ok(authInfo=info))
        if not roles:
            a.send("client.stats_denied", "admin", command(), fail(13), allowed=False)
        elif roles == [limited]:
            # Non-secret placeholder. No transformation output is requested by this contract.
            opts = {"algorithm": "hmac-sha-256", "hmacKey": Binary(bytes(32), 8)}
            request = command(stages=[{"$queryStats": {"transformIdentifiers": opts}}])
            a.send("client.stats_transform_denied", "admin", request, fail(13), allowed=False)
    return ClientHistory("driver-query_stats_access", tuple(a.calls), profile="secure")
