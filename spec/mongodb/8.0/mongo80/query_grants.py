"""One query statistics access decision on each fresh authorized deployment."""

from dataclasses import replace

from . import query_stats as stats, query_telemetry as sample
from .client import ClientHistory, ComparedCall
from .placement import cursor
from .secure import Access, SHA256
from .terms import Bag, Contains, FreshPassword, GrantedActions, NamespaceIn, fail, ok, require


PREFIX = "driver-query_stats_privileges_"
CREATE = "client.stats_profile"
IDENTITY = "client.stats_identity"
ACCEPT = "client.stats_admitted"
DENY = "client.stats_forbidden"
STAGE = "client.stats_stage"
ACTION = "client.stats_action"
READ, MASK = stats.ACTIONS
ROLES = {"empty": (), "plain": (READ,), "transformed": (MASK,), "both": stats.ACTIONS, "monitor": stats.ACTIONS}


def program(kind, transform):
    require(kind in ROLES and type(transform) is bool, "fixed statistics privilege decision")
    owner = Access()
    owner.bootstrap()
    grants = ROLES[kind]
    user = "statisticsReader"
    roles, effective = [], []
    if kind == "monitor":
        roles = [{"role": "clusterMonitor", "db": "admin"}]
        effective = GrantedActions(stats.ACTIONS)
    elif grants:
        role = {"role": "statisticsRole", "db": "admin"}
        roles = [role]
        scopes = [{"resource": {"cluster": True}, "actions": list(grants)}]
        effective = [{"resource": {"cluster": True}, "actions": Bag(list(grants))}]
        owner.send(CREATE, "admin", {"createRole": role["role"], "roles": [], "privileges": scopes}, ok())
    owner.send(CREATE, "admin", {"createUser": user, "pwd": FreshPassword(), "mechanisms": [SHA256],
                                 "roles": roles}, ok())
    owner.login("admin", user)
    who = Contains({"authenticatedUsers": [{"user": user, "db": "admin"}],
                    "authenticatedUserRoles": roles, "authenticatedUserPrivileges": effective})
    owner.send(IDENTITY, "admin", {"connectionStatus": 1, "showPrivileges": True}, ok(authInfo=who))
    # Suppress all rows so success depends only on authorization and stage
    # acceptance, irrespective of the collection of samples on this process.
    body = {"$queryStats": sample.OPTIONS if transform else {}}
    request = stats.command(stages=[body, {"$match": {"$expr": {"$eq": [1, 2]}}}])
    allowed = READ in grants and (not transform or MASK in grants)
    success = cursor([], NamespaceIn("admin"))
    denied = replace(fail(13), absent=("cursor",))
    rule = STAGE if kind == "transformed" else ACCEPT if allowed else DENY
    owner.send(rule, "admin", request, success if allowed else denied, allowed=allowed)
    if kind == "transformed":
        attempt = owner.calls[-1]
        alternate = Contains({"success": True, "reply": success, "events": attempt.expect.fields["events"]}, ("error",))
        owner.calls[-1] = ComparedCall.alongside(attempt, ACTION, alternate)
    name = PREFIX + kind + ("_transform" if transform else "_raw")
    return ClientHistory(name, tuple(owner.calls), profile="secure")


def histories():
    return [program(kind, transform) for kind in ROLES for transform in (False, True)]
