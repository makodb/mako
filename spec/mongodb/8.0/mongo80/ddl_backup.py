"""Observe the router's backup lock while a shard-key refinement is in progress."""

from dataclasses import replace

from . import primary_catchup, redistribution, refinement, replica, reshard_recovery as recovery, routing
from .histories import read_all
from .terms import Contains, History, IfPresent, Kind, Number, ReplicaShardResult, TextIncludes, ok, require
from .voters import HOSTS, WIRE


NAME = "voter_backup_refine"
SUITE = "backup-refinement"
POINT = "hangBeforeRemovingCoordinatorDocument"
MESSAGE = "Cannot take lock while DDL operation is in progress"


def configure(name, enabled):
    require(name == POINT and type(enabled) is bool, "the refinement coordinator on the private shard")
    cmd = {"configureFailPoint": name, "mode": "alwaysOn" if enabled else "off", "$db": "admin"}
    return primary_catchup.Fixture("primary", cmd, ok())


def reached():
    cmd = {"waitForFailPoint": POINT, "timesEntered": 1, "maxTimeMS": 45000, "$db": "admin"}
    return primary_catchup.Fixture("primary", cmd, ok())


def flush(lock):
    require(type(lock) is bool, "boolean router backup control")
    if not lock:
        plain = routing.admin("backup.ddl_flush", {"fsync": 1, "lock": False}, ok())
        return recovery.before(recovery.route(plain), reached())
    # The release assertion checks command failure and the DDL message.
    # libmongoc also specifies handling of a missing or zero server code.
    denied = Contains({"ok": Number(0), "code": IfPresent(Kind.INTEGER), "errmsg": TextIncludes((MESSAGE,))})
    return recovery.before(recovery.route(routing.admin("backup.ddl_lock", {"fsync": 1, "lock": True}, denied)))


def history():
    p = refinement.Refinement("backup")
    p.build("candidate", refinement.EXTENDED)
    index = p.m.steps[-1]
    raw = ReplicaShardResult(HOSTS, index.expect.fields["raw"].result)
    p.m.steps[-1] = replace(index, rules=(*WIRE, "backup.ddl_index"), expect=ok(raw=raw))
    p.indexes()
    steps = [*recovery.bootstrap(active="backup.ddl_shard"), *map(recovery.route, p.m.steps)]
    p.refine(refinement.EXTENDED)
    change = recovery.route(p.m.steps.pop())
    # The router's own identity command runs on the main connection. A
    # second connection issues the refinement once the pause is armed.
    start = len(steps)
    steps.append(recovery.before(recovery.route(routing.identity()), configure(POINT, True)))
    steps.extend((flush(False), flush(True)))
    steps.append(recovery.before(replace(change, start_before=len(steps) - start), configure(POINT, False)))
    offset = len(p.m.steps)
    p.insert((4, 15))
    read_all(p.m)
    p.indexes()
    steps.extend(map(recovery.route, p.m.steps[offset:]))
    steps.append(recovery.route(routing.admin("backup.ddl_release", {"fsync": 1, "lock": True}, ok())))
    steps.append(recovery.route(routing.admin("backup.ddl_release", {"fsyncUnlock": 1}, ok())))
    steps.append(recovery.route(redistribution.toggle(True)))
    return History(NAME, tuple(steps), replica.VOTERS)
