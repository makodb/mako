"""Observe the cluster read default at a router with a single three-voter config shard."""

from dataclasses import dataclass, fields, replace

from . import read_isolation as isolation, redistribution, replica, reshard_recovery, retry_timeouts
from . import routing, sync_chaining, voters
from .terms import History, ok, require


NAME = "voter_router_default_lag"
SUITE = "routed-lag"


@dataclass(frozen=True, kw_only=True)
class Controlled(voters.MemberStep):
    before: tuple[retry_timeouts.Replication, ...]


def via_router(step):
    """Read each secondary's committed prefix and the primary's counters directly."""
    if step.via in ("left", "right"):
        require("isolation.barrier" in step.rules, "secondary prefix check")
        return step
    require(step.via == "primary", "single data shard")
    if step.command == "serverStatus":
        return replace(step, rules=(*step.rules, "isolation.shard_counter"))
    if isinstance(step, sync_chaining.Controlled):
        require(step.command == "insert" and step.wait_seconds == 0, "pause at the insert boundary")
        held = step.request["writeConcern"]["w"] == 1
        ordinary = {field.name: getattr(step, field.name) for field in fields(voters.MemberStep)}
        routed = Controlled(**ordinary, before=retry_timeouts.controls(held))
        return replace(routed, via="router", member_event="", rules=(*step.rules, "isolation.route_write"))
    if step.command == "insert":
        rule = "isolation.route_write"
    elif step.command == "setDefaultRWConcern":
        rule = "defaults.route_set"
    elif step.command in isolation.COMMANDS:
        rule = "isolation.route_read"
    else:
        require(step.command in ("startSession", "endSessions"), "session management")
        return replace(step, via="router", rules=(*voters.WIRE, "isolation.route_session"))
    return replace(step, via="router", rules=(*step.rules, rule))


def history():
    steps = list(reshard_recovery.bootstrap(active="isolation.route_active"))
    db = routing.admin("route.database", {"enableSharding": voters.DB, "primaryShard": routing.SHARD}, ok())
    steps.append(reshard_recovery.route(db))
    steps.extend(via_router(step) for step in isolation.causal())
    steps.append(reshard_recovery.route(redistribution.toggle(True)))
    return History(NAME, tuple(steps), replica.VOTERS)
