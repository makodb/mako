"""Rejections of empty and NUL-containing collection names on the wire and in C."""

from dataclasses import replace

from . import option_pairs, replica, stable_client
from .histories import read_all
from .model import Model
from .operator_trials import WIRE, failure
from .terms import BsonLimit, Code, Long, ObjectId, Step, require

PREFIX = "bad_namespace_"
READ = "namespace.read"
WRITE = "namespace.write"
PLAN = "namespace.explain"
CLIENT = "client.name_command"
NAMES = ("", "\0", "a\0b")


def ordinary(name):
    yield READ, "aggregate", {"aggregate": name, "pipeline": [], "cursor": {}}
    yield READ, "count", {"count": name}
    yield READ, "distinct", {"distinct": name, "key": "a"}
    yield READ, "find", {"find": name}
    yield READ, "getMore", {"getMore": Long(123456), "collection": name}
    yield WRITE, "insert", {"insert": name, "documents": [{"q": {"a": 1}, "u": {"a": 2}}]}
    yield WRITE, "update", {"update": name, "updates": [{"q": {"a": 1}, "u": {"a": 2}}]}
    yield WRITE, "delete", {"delete": name, "deletes": [{"q": {"a": 1}, "limit": 1}]}
    yield WRITE, "findAndModify", {"findAndModify": name, "update": {"a": 2}}


def cases(name):
    yield from ordinary(name)
    yield PLAN, "inline", {"aggregate": name, "pipeline": [], "explain": True}
    for _, tag, inner in ordinary(name):
        if tag not in ("aggregate", "insert", "getMore"):
            yield PLAN, "explain_" + tag, {"explain": inner}


CACHE = "namespace.cache"
CATALOG = "namespace.catalog"
DDL = "namespace.change"
ADMIN = "namespace.qualified"
OUT = "namespace.output"
ROOT = "namespace.file_root"


def additional(name, driver, prefix=""):
    def database_for(tag):
        return database(PREFIX + prefix + tag, driver) + "."

    for command in ("planCacheListFilters", "planCacheClearFilters", "planCacheClear"):
        yield CACHE, command, {command: name}
    yield CACHE, "planCacheSetFilter", {"planCacheSetFilter": name, "query": {}, "indexes": [{"a": 1}]}
    for command in ("listIndexes", "collStats", "validate"):
        yield CATALOG, command, {command: name}
    yield CATALOG, "dataSize", {"dataSize": database_for("dataSize") + name}
    for command in ("drop", "create", "compact", "reIndex"):
        yield DDL, command, {command: name}
    yield DDL, "cloneInput", {"cloneCollectionAsCapped": name, "toCollection": "b", "size": 1024}
    yield DDL, "cloneOutput", {"cloneCollectionAsCapped": "a", "toCollection": name, "size": 1024}
    yield DDL, "convertToCapped", {"convertToCapped": name, "size": 1024}
    yield DDL, "createIndexes", {"createIndexes": name, "indexes": [{"key": {"a": 1}, "name": "a1"}]}
    yield DDL, "dropIndexes", {"dropIndexes": name, "index": "*"}
    yield DDL, "collMod", {"collMod": name, "index": {"keyPattern": {"a": 1}, "expireAfterSeconds": 60}}
    ns = database_for("renameFrom")
    yield ADMIN, "renameFrom", {"renameCollection": ns + name, "to": ns + "b"}
    ns = database_for("renameTo")
    yield ADMIN, "renameTo", {"renameCollection": ns + "a", "to": ns + name}
    yield ADMIN, "cleanupOrphaned", {"cleanupOrphaned": database_for("cleanupOrphaned") + name}
    for stage in ("$out", "$merge"):
        yield OUT, stage[1:], {"aggregate": "a", "pipeline": [{stage: name}], "cursor": {}}
    functions = {"map": Code("function () { emit(this.a, 1); }"),
                 "reduce": Code("function (k, vs) { return Array.sum(vs); }")}
    yield OUT, "mapInput", {"mapReduce": name, **functions, "out": "b"}
    yield OUT, "mapOutput", {"mapReduce": "a", **functions, "out": name}
    for op in ("merge", "reduce"):
        yield OUT, "map_" + op, {"mapReduce": "a", **functions, "out": {op: name}}


ROUTED = "namespace.sharding"
ROUTE_CLIENT = "client.name_routed"
LOCAL_ONLY = frozenset({"cleanupOrphaned", "cloneCollectionAsCapped", "compact", "reIndex"})


def sharding(name, driver):
    def qualified(tag):
        return database(PREFIX + "router_" + tag, driver) + "." + name

    floor = {"_id": BsonLimit.MIN_KEY}
    ceiling = {"_id": BsonLimit.MAX_KEY}
    yield ROUTED, "enableSharding", {"enableSharding": name}
    yield ROUTED, "mergeChunks", {"mergeChunks": qualified("mergeChunks"), "bounds": [floor, ceiling]}
    yield ROUTED, "shardCollection", {"shardCollection": qualified("shardCollection"), "key": {"_id": 1}}
    yield ROUTED, "split", {"split": qualified("split"), "find": {}}
    # The release cases use unqualified arguments in these last three positions.
    yield ROUTED, "moveChunk", {"moveChunk": name, "find": {}, "to": "unused"}
    yield ROUTED, "movePrimary", {"movePrimary": name, "to": "unused"}
    yield ROUTED, "updateZoneKeyRange", {"updateZoneKeyRange": name, "min": floor, "max": ceiling, "zone": "3"}


def routed(name, driver):
    yield from cases(name)
    for rule, tag, command in additional(name, driver, prefix="router_"):
        if next(iter(command)) not in LOCAL_ONLY:
            yield rule, tag, command
    yield from sharding(name, driver)


def extended(driver):
    yield from grouped((additional(name, driver) for name in NAMES), driver)
    yield file_root(driver)


def file_root(driver, router=False):
    # The default empty root is not part of the release rejection test.
    commands = [{"filemd5": ObjectId(bytes(range(12))), "root": name} for name in NAMES if name]
    return build(ROOT, "filemd5", commands, driver=driver, router=router)


def database(label, driver):
    return ("c_" if driver else "w_") + label


def build(rule, tag, commands, *, driver, router=False):
    label = PREFIX + ("router_" if router else "") + tag
    # A truncated "a\0b" would silently target the populated "a".
    db = database(label, driver)
    m = Model(label, "a", db)
    m.issue({"insert": "a", "documents": [{"_id": 1, "a": 1}]})
    for command in commands:
        target = "admin" if rule in (ADMIN, ROUTED) else db
        expected = failure(73 if rule == ROOT else (73, 26))
        m.steps.append(Step((*WIRE, rule), {**command, "$db": target}, expected))
        read_all(m)
    plan = m.finish()
    if router:
        plan = replace(plan, profile=replica.ROUTER)
    return option_pairs.monitored(plan, ROUTE_CLIENT if router else CLIENT) if driver else plan


def grouped(streams, driver, router=False):
    for rows in zip(*streams, strict=True):
        rule, tag, _ = rows[0]
        require(all(r == rule and t == tag for r, t, _ in rows), "one namespace operand per group")
        yield build(rule, tag, [cmd for _, _, cmd in rows], driver=driver, router=router)


def histories(*, driver):
    yield from grouped((cases(name) for name in NAMES), driver)
    yield from extended(driver)


def routers(*, driver):
    yield from grouped((routed(name, driver) for name in NAMES), driver, router=True)
    yield file_root(driver, router=True)


def selected(driver, router=False):
    plans = (routers if router else histories)(driver=driver)
    return list(stable_client.ordinary(plans) if driver else plans)
