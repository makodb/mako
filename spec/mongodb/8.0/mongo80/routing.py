"""One config replica set, one router and no other shards. No remote placement."""

from dataclasses import replace

from . import replica
from .client import Client, ComparedCall, simple_commands
from .histories import read_all
from .model import Model
from .terms import ConfigReplyVersion, Contains, History, Kind, NamedEntry, Number, Ref, SourceReview, Step
from .terms import UniqueKeys, fail, ok, require


WIRE = ("wire.body", "wire.frame")
CONFIG = Ref("configConnection", Kind.STRING)
SHARD = "config"


def admin(rule, request, expected, *, member=False):
    require("$db" not in request, "admin request without database")
    return Step((*WIRE, rule), {**request, "$db": "admin"}, expected, on_member=member)


def hello():
    return admin("route.hello", {"hello": 1}, ok(msg="isdbgrid", isWritablePrimary=True,
                                                maxWireVersion=Number(25, True)))


def listing(active=True):
    shard = Contains({"_id": SHARD, "host": CONFIG, "state": Number(1, True)})
    return admin("route.shards" if active else "route.dedicated", {"listShards": 1},
                 ok(shards=[shard] if active else []))


def bootstrap():
    first, ready, config, _ = replica.bootstrap().steps
    spec = {**first.request["replSetInitiate"], "configsvr": True}
    begin = replace(first, rules=(*first.rules, "route.initiate"), on_member=True,
                    request={**first.request, "replSetInitiate": spec})
    echo = Contains({**spec, "members": [Contains(spec["members"][0])], "version": ConfigReplyVersion()})
    verify = replace(config, rules=(*config.rules, "route.config"), expect=ok(config=echo), on_member=True)
    version = admin("route.version", {"getParameter": 1, "featureCompatibilityVersion": 1},
                    ok(featureCompatibilityVersion=Contains({"version": "8.0"})), member=True)
    transition = admin("route.transition", {"transitionFromDedicatedConfigServer": 1}, ok())
    return History(replica.ROUTER_INIT, (begin, replace(ready, on_member=True), verify, version,
                                         hello(), listing(False), transition, listing()), replica.ROUTER)


def identity():
    return admin("route.identity", {"isdbgrid": 1}, ok(isdbgrid=Number(1, True), hostname=Kind.NONEMPTY))


def unique_names():
    return Contains({k: UniqueKeys() for k in ("map", "hosts", "connStrings")})


def address_map():
    step = admin("route.addresses", {"getShardMap": 1},
                 ok(map=NamedEntry(SHARD, CONFIG), hosts=NamedEntry(replica.MEMBER, SHARD),
                    connStrings=NamedEntry(CONFIG, SHARD)))
    return replace(step, review=SourceReview("route.map", unique_names()))


def enable(database, primary=None):
    require(type(database) is str and database.startswith(("route_", "catalog_route_watch_")) and "." not in database,
            "dedicated application database")
    command = {"enableSharding": database}
    if primary is not None:
        require(primary in (SHARD, "unknown"), "one config shard")
        command["primaryShard"] = primary
    if primary == "unknown":
        return admin("route.conflict", command, fail())
    return admin("route.database", command, ok())


def databases(db, present):
    command = {"listDatabases": 1, "filter": {"name": db}, "nameOnly": True}
    return admin("route.visible", command, ok(databases=[{"name": db}] if present else []))


def application(explicit):
    name = "route_explicit" if explicit else "route_auto"
    m = Model(name, "records", name)
    c = m.collection
    m.steps.extend([databases(name, False), enable(name, SHARD if explicit else None)])
    m.issue({"insert": c, "documents": [{"_id": i, "v": i} for i in (3, 1, 2)]})
    m.steps.append(databases(name, True))
    read_all(m)
    if explicit:
        m.steps.append(enable(name, "unknown"))
        read_all(m)
    handle = m.issue({"find": c, "sort": {"_id": -1}, "batchSize": 2})
    m.issue({"getMore": handle, "collection": c})
    m.issue({"update": c, "updates": [{"q": {"_id": 2}, "u": {"$inc": {"v": 5}}}]})
    m.issue({"delete": c, "deletes": [{"q": {"_id": 3}, "limit": 1}]})
    read_all(m)
    m.steps.append(listing())
    return replace(m.finish(), profile=replica.ROUTER)


def histories():
    member = admin("route.state", {"shardingState": 1},
                   ok(enabled=True, configServer=CONFIG, shardName=SHARD), member=True)
    yield History("route_identity", (hello(), identity(), listing(), address_map()), replica.ROUTER)
    yield History("route_member", (member, admin("route.member_only", {"shardingState": 1}, fail()),
                                   listing()), replica.ROUTER)
    for name, command in (("listShards", 1), ("getShardMap", 1), ("enableSharding", "route_invalid")):
        denial = Step((*WIRE, "route.admin"), {name: command, "$db": "route_ordinary"}, fail())
        yield History("route_admin_" + name, (denial, listing()), replica.ROUTER)
    yield application(False)
    yield application(True)


def standalone():
    disabled = admin("route.disabled", {"shardingState": 1}, ok(enabled=False))
    yield History("route_standalone", (disabled, *(
        admin("route.router_only", {name: arg}, fail()) for name, arg in
        (("isdbgrid", 1), ("listShards", 1), ("enableSharding", "route_invalid"))), disabled))


def clients():
    plan = simple_commands("router", "client.router",
                           [identity(), listing(), enable("route_client")])
    yield replace(plan, profile=replica.ROUTER)
    separate = simple_commands("router-map", "client.router", [replace(address_map(), review=None)])
    call, = separate.steps
    call = replace(call, rules=(*call.rules, "client.router_addresses"))
    compared = ComparedCall.alongside(call, "client.router_map", Contains({"reply": unique_names()}))
    yield replace(separate, profile=replica.ROUTER, steps=(compared,))
    c = Client("routed_crud")
    c.insert([{"_id": i, "v": 10 + i} for i in (4, 2, 1, 3, 5)], many=True)
    c.find({"_id": {"$gt": 0}}, sort={"_id": 1}, batchSize=2, projection={"v": 1})
    c.update({"_id": 4}, {"$inc": {"v": 3}})
    c.delete({"_id": 3})
    c.count({"v": {"$gte": 14}})
    c.find({}, sort={"_id": -1})
    yield replace(c.finish(), profile=replica.ROUTER)
