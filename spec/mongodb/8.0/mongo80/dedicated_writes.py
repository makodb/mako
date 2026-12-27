"""First assignments on a router whose config server holds no application data."""

from dataclasses import replace

from . import dedicated, owners, replica, routing
from .model import Model
from .terms import (AddressMap, Bag, Contains, History, IfPresent, Long, NamedEntry, Number, OnlyValue, ShardResult,
                    SourceReview, Step, ok, require)


SUITE = "dedicated-writes"
FIRST = ("insert", "update", "findAndModify", "create", "createIndexes")


def mapping():
    def inverse(config, data):
        return AddressMap((NamedEntry(config, routing.SHARD), NamedEntry(data, owners.SHARD)))

    addresses = AddressMap((NamedEntry(routing.SHARD, routing.CONFIG), NamedEntry(owners.SHARD, owners.ADDRESS)))
    step = routing.admin("dedicated.addresses", {"getShardMap": 1},
                         ok(map=addresses, hosts=inverse(replica.MEMBER, owners.HOST),
                            connStrings=inverse(routing.CONFIG, owners.ADDRESS)))
    return replace(step, review=SourceReview("dedicated.mapping", routing.unique_names()))


def empty_config():
    request = {dedicated.COMMAND: 1}
    start = ok(state="started", shard=routing.SHARD, dbsToMove=IfPresent([]), collectionsToMove=IfPresent([]))
    return (routing.admin("dedicated.start", request, start), dedicated.completion(), dedicated.listing("only"))


def absent(db):
    cursor = Contains({"ns": "config.databases", "id": Long(0), "firstBatch": []})
    return Step((*routing.WIRE, "dedicated.unassigned"), owners.primary_row(db, owners.SHARD).request,
                ok(cursor=cursor))


def create(m, command):
    indexes = command != "create"
    initial = command == "createIndexes"
    secondary = {"name": "v_1", "key": {"v": 1}}
    rules = (*routing.WIRE, "dedicated.create")
    if not initial:
        yield Step(rules, {"create": m.collection, "$db": m.database}, ok())
        yield owners.primary_row(m.database, owners.SHARD)
    if indexes:
        request = {"createIndexes": m.collection, "indexes": [secondary], "$db": m.database}
        # FCV 8.0 creates the namespace before dispatching the shard build.
        fields = {"createdCollectionAutomatically": IfPresent(False), "numIndexesAfter": IfPresent(Number(2, True))}
        report = ShardResult(owners.HOST, ok(**fields))
        index_rules = (*rules, "dedicated.index_report")
        review = None
        if initial:
            index_rules += ("dedicated.index_path",)
            flag = {"createdCollectionAutomatically": IfPresent(True)}
            review = SourceReview("dedicated.index_first", Contains({**flag, "raw": OnlyValue(Contains(flag))}))
        yield Step(index_rules, request, ok(**fields, raw=report), review=review)
        yield owners.primary_row(m.database, owners.SHARD)
    rows = [Contains({"name": "_id_", "key": {"_id": 1}})]
    if indexes:
        rows.append(Contains(secondary))
    cursor = Contains({"ns": m.database + "." + m.collection, "id": Long(0), "firstBatch": Bag(rows)})
    yield Step(rules, {"listIndexes": m.collection, "$db": m.database}, ok(cursor=cursor))


def first_write(command, *, reopen=False):
    require(command in (*FIRST, "existing") and (not reopen or command == "insert"), "selected first write")
    name = "dedicated_first_" + ("restart" if reopen else command)
    m = Model(name, "items", "route_" + name)
    steps = [*empty_config(), absent(m.database)]
    owners.route(m, {"find": m.collection, "filter": {}})
    steps.extend((m.steps.pop(), absent(m.database)))
    ddl = command in ("create", "createIndexes", "existing")
    if ddl:
        steps.extend(create(m, command))

    selector = {"_id": 1}
    update = {"$set": {"v": 7}}
    if command == "update":
        m.issue({"update": m.collection, "updates": [{"q": selector, "u": update, "upsert": True}]},
                sequence="updates")
    elif command == "findAndModify":
        m.issue({"findAndModify": m.collection, "query": selector, "update": update, "upsert": True, "new": True})
    else:
        m.issue({"insert": m.collection, "documents": [{**selector, "v": 7}]}, sequence="documents")
    step = m.steps.pop()
    rule = "owners.route" if ddl else "dedicated.first"
    steps.extend((replace(step, rules=(*step.rules, rule)), owners.primary_row(m.database, owners.SHARD),
                  *dedicated.read(m)))
    if reopen:
        steps.extend(dedicated.restart("only"))
        steps.extend((owners.primary_row(m.database, owners.SHARD), *dedicated.read(m)))
    steps.extend((routing.admin("dedicated.restore", {"transitionFromDedicatedConfigServer": 1}, ok()),
                  dedicated.listing("restore"), owners.primary_row(m.database, owners.SHARD), *dedicated.read(m)))
    # Both members can now be inspected. Check the newly restored config
    # shard separately to exclude a second physical copy.
    _, local = owners.resident(m, owners.SHARD)
    steps.append(local)
    return History(name, tuple(steps), replica.SHARDS)


def histories():
    return [History("dedicated_map", (*empty_config(), mapping()), replica.SHARDS),
            *(first_write(cmd) for cmd in (*FIRST, "existing"))]


def recovery():
    return first_write("insert", reopen=True)
