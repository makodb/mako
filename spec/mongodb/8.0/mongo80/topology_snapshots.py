"""Owned SDAM descriptions retained across callbacks on a private pool."""

from . import heartbeat_modes, replica, topology_events
from .client import Call
from .terms import Bag, Contains, Elements, Kind


SUITE = "topology-snapshots"
PREFIX = "mongoc_topology_description_"
COPY = "client.topology_copy"
SELECT = "client.topology_available"
RELEASE = "client.topology_release"
ROLES = {"standalone": ("Single", ["Standalone"]),
         replica.ROUTERS: ("Sharded", ["Mongos", "Mongos"]),
         replica.VOTERS: ("ReplicaSetWithPrimary", ["RSPrimary", "RSSecondary", "RSSecondary"])}


def snapshot(profile, ready):
    replica_set = profile == replica.VOTERS
    if ready:
        name, servers = ROLES[profile]
    else:
        name, servers = ("ReplicaSetNoPrimary" if replica_set else "Unknown"), []
    # An absent tag rules out both secondaries. A secondaryPreferred read
    # can still fall back to the primary. Mongos and standalone ignore tags.
    reads = {"default": ready, "secondary": ready, "taggedSecondary": ready and not replica_set,
             "taggedPreferred": ready}
    return {PREFIX + "new_copy": True, PREFIX + "type": name,
            PREFIX + "get_servers": Bag(list(servers)),
            PREFIX + "has_readable_server": reads, PREFIX + "has_writable_server": ready}


def release(which, remaining):
    result = Contains({"success": True, "logs": [], "events": [], "remaining": remaining}, ("error",))
    return Call((RELEASE,), None, {"api": PREFIX + "destroy", "snapshot": which}, result)


def history(profile):
    count = 1 + len(ROLES[profile][1])
    wait = {"topologies": Elements({"type": Kind.NONEMPTY}, minimum=count)}
    local = topology_events.control
    result = Contains({"success": True, "logs": [], "events": [],
                       "discovery": [snapshot(profile, flag) for flag in (False, True)]}, ("error",))
    inspect = Call((COPY, SELECT), None, {"api": "mongoc_client_pool_destroy"}, result)
    calls = (local("new_with_error", topology_events.OPEN), local("set_error_api", topology_events.OPEN),
             local("set_apm_callbacks", COPY, copyAt=count),
             local("pop", COPY, wait, waitFor="topology", count=count),
             heartbeat_modes.ping(), local("push", COPY), inspect,
             release("opening", 1), release("ready", 0))
    return topology_events.Lifecycle("driver-topology-copies-" + profile, calls, profile)


def histories():
    return [history(profile) for profile in ROLES]
