"""Topology lifecycles observed by C pool callbacks through destruction."""

from dataclasses import dataclass

from . import replica
from .client import Call, ClientHistory
from .selection_logs import POOL
from .terms import Bind, Contains, Elements, Kind, Ref


ROOT = "server_discovery_and_monitoring/unified/"
LIFECYCLE = "-emit-topology-changed-before-close"
PROFILES = {"standalone": "standalone", "sharded": replica.ROUTERS, "replicaset": replica.VOTERS}
OPEN = "client.topology_subscribe"
CLOSE = "client.topology_close"
ID = Ref("topology", Kind.OBJECT_ID)
PREFIX = "mongoc_apm_topology_"
CHANGE = PREFIX + "changed_get_"
FIRST = PREFIX + "opening_get_topology_id"
LAST = PREFIX + "closed_get_topology_id"


@dataclass(frozen=True)
class Lifecycle(ClientHistory):
    direct: bool = False


def control(action, rule, result=None, **kwargs):
    fields = {"success": True, "logs": [], "events": [], **(result or {})}
    return Call((rule,), None, {"api": POOL + action, **kwargs}, Contains(fields, ("error",)))


def transition(before, after):
    return {CHANGE + "topology_id": ID, CHANGE + "previous_description": before,
            CHANGE + "new_description": after}


def notifications(profile):
    # A named replica set can discover the primary in any position. Preserve
    # continuity across callbacks without fixing which member answers first.
    if profile == replica.VOTERS:
        phases = [transition("Unknown", "ReplicaSetNoPrimary"),
                  transition("ReplicaSetNoPrimary", Bind("phase1", Kind.NONEMPTY)),
                  transition(Ref("phase1", Kind.NONEMPTY), Bind("phase2", Kind.NONEMPTY)),
                  transition(Ref("phase2", Kind.NONEMPTY), "ReplicaSetWithPrimary"),
                  transition("ReplicaSetWithPrimary", "Unknown")]
    else:
        role = "Sharded" if profile == replica.ROUTERS else "Single"
        phases = [transition("Unknown", "Unknown"), transition("Unknown", role)]
        if profile == replica.ROUTERS:
            phases.append(transition(role, role))
        phases.append(transition(role, "Unknown"))
    return [{FIRST: Bind(ID.name, ID.kind)}, *phases, {LAST: ID}]


def history(suite):
    profile = PROFILES[suite]
    changes = notifications(profile)
    count = len(changes) - 3
    wait = {"topologies": Elements({"type": Kind.NONEMPTY}, minimum=count)}
    calls = (control("new_with_error", OPEN), control("set_error_api", OPEN),
             control("set_apm_callbacks", OPEN, observeLifecycle=True),
             control("pop", OPEN, wait, waitFor="topology", count=count),
             control("push", CLOSE), control("destroy", CLOSE, {"discovery": changes}))
    return Lifecycle("driver-topology-lifecycle-" + suite, calls, profile)


def histories():
    return [history(suite) for suite in PROFILES]
