"""Versioned API exclusions with unversioned state transitions as controls."""

from dataclasses import replace

from . import (admission, capped, concern_options, interval_moves, map_reduce, owners, partitions, refinement,
               replica, routing)
from .histories import read_all
from .model import Model
from .roles import Roles
from .terms import Contains, Elements, History, IfPresent, SourceReview, ok, require
from .users import Users

SUITE = "api-exclusions"


def close(pair, steps):
    """Repeat a pure observation after denial and before the admitted mutation."""
    control = steps.pop()
    require(control.command == pair and steps, "matched command and read")
    probe = steps[-1]
    require(probe.command in ("rolesInfo", "usersInfo", "collStats", "listCollections", "find"),
            "reusable read")
    steps.extend((admission.strict(control.request), probe, control))


def graph():
    r = Roles("strict")
    r.write("createRole", "reader", roles=[], privileges=[r.resource("items", "find")])
    r.info(showPrivileges=True)
    for command, params in (
        ("createRole", {"roles": [], "privileges": [r.resource("items", "insert")]}),
        ("updateRole", {"privileges": [r.resource("items", "update")]}),
        ("grantPrivilegesToRole", {"privileges": [r.resource("reports", "find")]}),
        ("grantRolesToRole", {"roles": ["reader"]}),
        ("revokeRolesFromRole", {"roles": ["reader"]}),
        ("revokePrivilegesFromRole", {"privileges": [r.resource("reports", "find")]}),
        ("dropRole", {}),
    ):
        r.write(command, "editor", **params)
        close(command, r.steps)
        r.info(showPrivileges=True)
    r.write("dropRole", "reader")
    r.info()
    return r.finish()


def user():
    u = Users("strict")
    r = u.roles
    r.write("createRole", "reader", roles=[], privileges=[r.resource("items", "find")])
    u.info()
    u.create("subject")
    close("createUser", r.steps)
    u.info("subject", showPrivileges=True)
    u.info("subject", showPrivileges=True)
    for command, options in (("updateUser", {"customData": {"project": "books"}}),
                             ("grantRolesToUser", {"roles": ["reader"]}),
                             ("revokeRolesFromUser", {"roles": ["reader"]}),
                             ("dropUser", {})):
        u.write(command, "subject", **options)
        close(command, r.steps)
        if u.catalog:
            u.info("subject", showPrivileges=True)
    u.info()
    r.write("dropRole", "reader")
    r.info()
    return u.finish()


def copies():
    c = capped.Collection("strict")
    c.insert(2)
    c.insert(4)
    c.stats()
    other = c.copy("snapshot")
    close("cloneCollectionAsCapped", c.m.steps)
    other.stats()
    c.stats()
    c.copy()
    close("convertToCapped", c.m.steps)
    for coll in (c, other):
        coll.stats()
        read_all(coll.m)
    return c.m.finish()


def rename():
    m = Model("strict_rename", "original", "catalog_strict_rename")
    m.issue({"insert": m.collection, "documents": [{"_id": 1}]})
    listing = {"listCollections": 1, "filter": {"name": m.collection}, "nameOnly": True}
    m.issue(listing)
    m.issue({"renameCollection": m.database + "." + m.collection,
             "to": m.database + ".renamed", "dropTarget": False})
    close("renameCollection", m.steps)
    m.issue(listing)
    read_all(m)
    return m.finish()


def js():
    o = map_reduce.example("api")
    o.read(o.source)
    map_reduce.run(o, map_reduce.INLINE)
    close("mapReduce", o.steps)
    o.read(o.source)
    return o.finish()


def version(step):
    return replace(admission.strict(step.request), on_member=step.on_member)


def router():
    db = "route_strict_placement"
    p = refinement.Refinement("strict")
    steps = p.m.steps
    shard = next(s for s in steps if s.command == "shardCollection")
    steps.insert(steps.index(shard), version(shard))
    for op in (routing.address_map(), routing.enable(db, routing.SHARD)):
        steps.extend((version(op), op))
    clean = routing.admin("refresh.clean", {"cleanupOrphaned": p.ns}, ok(), member=True)
    steps.extend((version(clean), clean))
    steps.append(concern_options.metadata(p))
    for allow in (False, True):
        p.migrations(allow)
        change = steps.pop()
        steps.extend((version(change), steps[-1], change, concern_options.metadata(p)))
    p.build("candidate", refinement.EXTENDED)
    steps.append(concern_options.metadata(p))
    p.refine(refinement.EXTENDED)
    change = steps.pop()
    steps.extend((version(change), steps[-1], change, concern_options.metadata(p)))
    return refinement.finish(p)


def cluster():
    """Check registration and ownership on the same two privately bound members."""
    m = Model("strict_cluster", "docs", "route_strict_intervals")
    steps = m.steps
    for command in ({"addShard": owners.ADDRESS, "name": owners.SHARD},
                    {"removeShard": owners.SHARD}, {"transitionToDedicatedConfigServer": 1}):
        steps.extend((owners.listing(), admission.strict({**command, "$db": "admin"}), owners.listing(),
                      owners.identity(True)))

    ns = m.database + "." + m.collection
    primary, select = owners.assignment(m.database, routing.SHARD)
    steps.append(select)
    m.issue({"insert": m.collection, "documents": interval_moves.seed()})
    steps.extend(interval_moves.split(ns))
    chunks = partitions.Intervals(primary)
    chunks.split(0)
    chunks.split(100)
    partitions.catalog(m, chunks, initial=True)

    def observe():
        partitions.catalog(m, chunks)
        interval_moves.observe(m, chunks)

    # Each denial precedes an identical eligible migration. The first
    # control cuts out [10, 30). The second moves the chunk containing 0.
    move = interval_moves.command(ns, 10, 30)
    steps.append(version(move))
    observe()
    interval_moves.selection(chunks, 10, 30)
    steps.append(move)
    observe()
    request = {"moveChunk": ns, "find": {"_id": 0}, "to": owners.SHARD, "_waitForDelete": True}
    move = routing.admin("partition.expand", request, ok())
    steps.append(version(move))
    observe()
    chunks.move(owners.SHARD, point=0)
    steps.append(move)
    observe()
    return replace(m.finish(), profile=replica.SHARDS)


def primary():
    db = "route_strict_primary"
    donor, selection = owners.assignment(db, routing.SHARD)
    control = owners.change(db, owners.SHARD)
    original = owners.primary_row(db, donor)
    final = owners.primary_row(db, owners.SHARD)
    strict = version(control)
    strict = replace(strict, rules=(*strict.rules, "api.primary"),
                     review=SourceReview("api.primary_execution", control.expect))
    unchanged = replace(original, rules=(*original.rules, "api.unchanged"),
                        review=SourceReview("api.primary_moved", final.expect))
    return History("strict_primary", (selection, original, strict, unchanged, control, final), replica.SHARDS)


def catalog(commands, stable_rows, declarations, profile):
    """Predict advertised versions before connecting. Availability varies by role."""
    listed = {r["symbol"] for r in stable_rows if r["role"] == "dbcommand" and r["v1"]}
    versions = {r["command"]: r["apiVersion"] for r in declarations if "command" in r and "apiVersion" in r}
    required = {"find", "serverStatus", "hello", "aggregate", "insert", "delete", "update", "listCommands"}
    if profile == replica.ROUTER:
        required.update(("movePrimary", "moveRange", "moveChunk", "listShards", "shardCollection"))
    fields = {}
    for row in commands:
        name = row["command"]
        if row["removed"]:
            continue
        admitted = versions[name] == "1" if name in versions else name in listed
        deprecated = Elements("1") if admitted and name != "find" else []
        item = Contains({"apiVersions": ["1"] if admitted else [], "deprecatedApiVersions": deprecated})
        fields[name] = item if name in required else IfPresent(item)
    require(required <= fields.keys(), "known API metadata anchors")
    command = routing.admin("api.advertisement", {"listCommands": 1}, ok(commands=Contains(fields)))
    return History("api_advertised_" + profile, (command,), profile)


def histories(commands, stable_rows, declarations):
    yield from (graph(), user(), copies(), rename(), js(), router(), cluster(), primary())
    for profile in ("standalone", "replica", replica.ROUTER):
        yield catalog(commands, stable_rows, declarations, profile)
