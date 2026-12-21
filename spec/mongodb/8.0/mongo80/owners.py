"""One config shard and an independently initiated empty shard replica set."""

from dataclasses import dataclass, replace

from . import replica, routing
from .client import simple_commands
from .terms import Bag, Contains, History, Kind, Long, Number, Ref, Step, fail, ok


SET = "dataRS"
SHARD = "east"
HOST = Ref("dataMember", Kind.STRING)
ADDRESS = Ref("dataConnection", Kind.STRING)


@dataclass(frozen=True)
class DataStep(Step):
    """Direct the message to the separate data member."""


def primary():
    member = {"_id": 0, "host": HOST}
    spec = {"_id": SET, "members": [member]}
    echo = Contains({"_id": SET, "members": [Contains(member)]})
    rules = (*routing.WIRE, "owners.member")
    return (DataStep((*rules, "replica.initiate"), {"replSetInitiate": spec, "$db": "admin"}, ok()),
            DataStep((*rules, "replica.primary"), {"hello": 1, "$db": "admin"},
                     ok(isWritablePrimary=True, setName=SET, hosts=[HOST], primary=HOST, me=HOST,
                        logicalSessionTimeoutMinutes=Number(30, True)),
                     pending=ok(isWritablePrimary=False)),
            DataStep((*rules, "replica.config"), {"replSetGetConfig": 1, "$db": "admin"}, ok(config=echo)))


def identity(active):
    if active:
        rule = "owners.identity"
        expected = ok(enabled=True, configServer=routing.CONFIG, shardName=SHARD)
    else:
        rule, expected = "owners.unregistered", ok(enabled=False)
    return DataStep((*routing.WIRE, rule), {"shardingState": 1, "$db": "admin"}, expected)


def registered():
    return Bag([Contains({"_id": name, "host": address, "state": Number(1, True)}, ("maxSize",))
                for name, address in ((routing.SHARD, routing.CONFIG), (SHARD, ADDRESS))])


def listing():
    return routing.admin("owners.list", {"listShards": 1}, ok(shards=registered()))


def bootstrap():
    command = {"addShard": ADDRESS, "name": SHARD}
    old = routing.admin("owners.legacy_size", {**command, "maxSize": 32}, fail(72))
    add = routing.admin("owners.admit", command, ok())
    steps = (*routing.bootstrap().steps, *primary(), identity(False), old,
             routing.listing(), identity(False), add, listing(), identity(True))
    return History(replica.SHARDS_INIT, steps, replica.SHARDS)


def metadata():
    command = {"find": "shards", "filter": {}, "projection": {"_id": 1, "host": 1, "state": 1, "maxSize": 1},
               "$db": "config"}
    cursor = Contains({"ns": "config.shards", "id": Long(0), "firstBatch": registered()})
    step = Step((*routing.WIRE, "owners.catalog"), command, ok(cursor=cursor))
    return History("owners_catalog", (step, identity(True), listing()), replica.SHARDS)


def client():
    return replace(simple_commands("owners_list", "client.owners", [listing()]), profile=replica.SHARDS)


def histories():
    return [bootstrap(), metadata()]
