"""Scoped routing refresh and administration with no potential recipient."""

from dataclasses import replace

from . import replica
from .client import simple_commands
from .histories import read_all
from .placement import Placement
from .range_cases import finish
from .ranges import Chunks, bounds, point
from .routing import CONFIG, SHARD, WIRE, admin, listing
from .terms import OneOf, Step, fail, ok, require


def populated(label):
    p = Placement("maintenance_" + label)
    p.shard()
    p.insert((1, 4), (2, 7))
    return p


def refresh(label, member=False):
    p = populated(label)
    read_all(p.m)
    for index, target in enumerate((p.ns, p.db, 1), 3):
        p.m.steps.append(admin("refresh.scope", {"flushRouterConfig": target}, ok(), member=member))
        p.insert((index, index * 5))
        read_all(p.m)
    p.distribution()
    return p.finish()


def cleanup():
    p = populated("cleanup")
    p.distribution()
    for options in ({}, {"startingFromKey": point(7)}):
        request = {"cleanupOrphaned": p.ns, **options}
        p.m.steps.append(admin("refresh.clean", request, ok(), member=True))
    p.m.steps.append(admin("refresh.primary", {"cleanupOrphaned": p.ns}, fail()))
    return finish(p)


def cleanup_ordinary():
    p = Placement("maintenance_ordinary")
    p.insert((1, 4), (2, 7))
    cmd = {"cleanupOrphaned": p.ns}
    wrong = Step((*WIRE, "refresh.clean_admin"), {**cmd, "$db": p.db}, fail(), on_member=True)
    p.m.steps.extend([wrong, admin("refresh.ordinary", cmd, ok(), member=True)])
    read_all(p.m)
    return p.finish()


def registration():
    p = populated("registration")
    p.m.steps.append(listing())
    # Only a private connection bound by the deployment is permitted.
    wrong_database = {"addShard": CONFIG, "name": "extra", "$db": p.db}
    p.m.steps.append(Step((*WIRE, "refresh.admin"), wrong_database, fail()))
    invalid = admin("refresh.address", {"addShard": {}, "name": "extra"}, fail())
    p.m.steps.append(replace(invalid, invalid_type="addShard"))
    p.m.steps.append(admin("refresh.unknown", {"removeShard": "missing"}, fail()))
    p.m.steps.append(listing())
    return finish(p)


def dedicated():
    p = populated("dedicated")
    p.m.steps.append(listing())
    command = {"transitionToDedicatedConfigServer": 1}
    p.m.steps.append(Step((*WIRE, "refresh.admin"), {**command, "$db": p.db}, fail()))
    # No remaining shard can own the data. The manual does not say when
    # the lack of a recipient is detected. Completion is impossible.
    blocked = OneOf((fail(), ok(state="started"), ok(state="ongoing")))
    p.m.steps.append(admin("refresh.no_recipient", command, blocked))
    p.m.steps.append(listing())
    return finish(p)


def migration(label):
    p = Chunks("migration_" + label)
    for boundary in (0, 10, 20):
        p.split(boundary)
    p.insert((1, 0), (2, 4), (3, 10), (4, 15), (5, 20))
    p.m.steps.append(listing())
    p.distribution()
    p.indexes()
    return p


def retained(p):
    require(p.cuts == {0, 10, 20}, "three original chunk boundaries")
    # The old adjacent chunks must still admit a merge with the original
    # outer bounds. A new interior split and read check the resulting range.
    p.merge(0, 20)
    p.split(10)
    p.m.steps.append(admin("migration.resume", {"balancerStart": 1}, ok()))
    return finish(p)


def chunks():
    p = migration("chunks")
    cmd = {"moveChunk": p.ns, "to": SHARD}
    find = {"find": point(4)}
    interval = {"bounds": bounds(0, 10)}
    for invalid in ({}, {**find, **interval}):
        p.m.steps.append(admin("migration.choice", {**cmd, **invalid}, fail()))
    for selector in (find, interval):
        p.m.steps.append(admin("migration.target", {**cmd, "to": "missing", **selector}, fail()))
    p.m.steps.append(Step((*WIRE, "migration.admin"), {**cmd, **interval, "$db": p.db}, fail()))
    return retained(p)


def ranges():
    p = migration("ranges")
    cmd = {"moveRange": p.ns, "toShard": SHARD}
    p.m.steps.append(admin("migration.range", cmd, fail()))
    minimum = {"min": point(0)}
    maximum = {"max": point(10)}
    for selector in (minimum, maximum, {**minimum, **maximum}):
        p.m.steps.append(admin("migration.target", {**cmd, "toShard": "missing", **selector}, fail()))
    elsewhere = {**cmd, **minimum, **maximum, "$db": p.db}
    p.m.steps.append(Step((*WIRE, "migration.admin"), elsewhere, fail()))
    return retained(p)


def histories():
    yield refresh("router")
    yield refresh("member", True)
    yield cleanup()
    yield cleanup_ordinary()
    yield registration()
    yield dedicated()
    yield chunks()
    yield ranges()


def clients():
    h = refresh("client")
    plan = simple_commands(h.name, "client.refresh", h.steps)
    yield replace(plan, profile=replica.ROUTER)
