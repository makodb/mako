"""One config shard and an independently initiated empty shard replica set."""

from dataclasses import dataclass, replace

from . import replica, routing
from .client import Client, simple_commands
from .model import Model
from .terms import Bag, ConfigReplyVersion, Contains, History, IfPresent, Kind, Long, Number, Ref, Step, fail, ok, require


SET = "dataRS"
SHARD = "east"
HOST = Ref("dataMember", Kind.STRING)
ADDRESS = Ref("dataConnection", Kind.STRING)


@dataclass(frozen=True)
class DataStep(Step):
    """Direct the message to the separate data member."""


@dataclass(frozen=True)
class PausedDrain(Step):
    """Continue diagnostics only on the specific premature completion.

    On the paused poll, 'removed' identifies a failure, never a pass.
    For the later two checks it describes the postcondition of that failure.
    The request sequence is fixed on either path.
    """
    removed: Contains | None = None

    def after_removal(self):
        require(self.removed is not None and "owners.wait_balancer" not in self.rules,
                "early removal cannot satisfy a paused poll")
        return replace(self, expect=self.removed, pending=None)


def primary():
    member = {"_id": 0, "host": HOST}
    spec = {"_id": SET, "members": [member]}
    echo = Contains({"_id": SET, "members": [Contains(member)], "version": ConfigReplyVersion()})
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
    return [bootstrap(), metadata(), placement(), transfer(), drain(), drain(paused=True)]


def clients():
    return [client(), placed_client(), placed_client(move=True)]


def assignment(db, destination, current=None):
    require(db.startswith(("route_", "catalog_route_watch_")) and "." not in db and destination in (SHARD, routing.SHARD)
            and current in (None, SHARD, routing.SHARD), "known database and shard")
    request = {"enableSharding": db, "primaryShard": destination}
    if current is not None and current != destination:
        return current, routing.admin("owners.conflict", request, fail())
    return destination, routing.admin("owners.assign", request, ok())


def primary_row(db, owner):
    request = {"find": "databases", "filter": {"_id": db},
               "projection": {"_id": 1, "primary": 1}, "$db": "config"}
    rows = [{"_id": db, "primary": owner}]
    return Step((*routing.WIRE, "owners.primary"), request,
                ok(cursor=Contains({"ns": "config.databases", "id": Long(0), "firstBatch": rows})))


def resident(m, owner):
    """Inspect private storage in a quiescent cluster without moving data."""
    require(owner in (SHARD, routing.SHARD), "known owner")
    request = {"find": m.collection, "filter": {}, "sort": {"_id": 1}, "$db": m.database}
    rows = sorted(m.state.data.values(), key=lambda row: row["_id"])
    for role in (SHARD, routing.SHARD):
        expected = ok(cursor=Contains({"id": Long(0), "ns": m.database + "." + m.collection,
                                       "firstBatch": rows if owner == role else []}))
        args = ((*routing.WIRE, "owners.resident"), request, expected)
        yield DataStep(*args) if role == SHARD else Step(*args, on_member=True)


def items(label):
    return [{"_id": i, "v": i * 10, "label": label} for i in (5, 7, 3, 6, 4, 2, 1)]


def route(m, request, **kwargs):
    handle = m.issue(request, **kwargs)
    step = m.steps[-1]
    m.steps[-1] = replace(step, rules=(*step.rules, "owners.route"))
    return handle


def placement():
    steps = []
    models = {}
    for owner in (routing.SHARD, SHARD):
        db = "route_owned_" + owner
        m = models[owner] = Model(db, "items", db)
        name, select = assignment(db, owner)
        _, again = assignment(db, owner, name)
        steps.extend((select, primary_row(db, name), again))
        route(m, {"insert": m.collection, "documents": items(owner)}, sequence="documents")
        steps.extend(m.steps)
        m.steps.clear()
        steps.extend(resident(m, name))
    handles = 0
    for owner, m in models.items():
        # The two collection models share a binding namespace in this history.
        m.state.handles = handles
        other = routing.SHARD if owner == SHARD else SHARD
        preserved, conflict = assignment(m.database, other, owner)
        steps.extend((conflict, primary_row(m.database, preserved)))
        steps.extend(resident(m, preserved))
        route(m, {"insert": m.collection, "ordered": True,
                  "documents": [{"_id": 1, "v": 0}, {"_id": 8, "v": 80}]})
        route(m, {"update": m.collection, "updates": [{"q": {"_id": 3}, "u": {"$inc": {"v": 7}}}]},
              sequence="updates")
        route(m, {"delete": m.collection, "deletes": [{"q": {"_id": 6}, "limit": 1}]}, sequence="deletes")
        route(m, {"count": m.collection, "query": {"v": {"$gte": 37}}})
        cursor = route(m, {"find": m.collection, "sort": {"_id": 1}, "batchSize": 4})
        route(m, {"getMore": cursor, "collection": m.collection, "batchSize": 4})
        route(m, {"getMore": cursor, "collection": m.collection})
        route(m, {"aggregate": m.collection, "pipeline": [{"$sort": {"_id": -1}}], "cursor": {}})
        steps.extend(m.finish().steps)
        steps.extend(resident(m, preserved))
        handles = m.state.handles
    return History("owners_placement", tuple(steps), replica.SHARDS)


def placed_client(*, move=False):
    db = "route_moved_client" if move else "route_owned_client"
    _, select = assignment(db, routing.SHARD if move else SHARD)
    admin = simple_commands("owners_assign", "client.owners_assign", [select])
    c = Client("owners_transfer" if move else "owners_routing")
    c.insert(items("client"), many=True)
    c.find({}, sort={"_id": 1}, batchSize=3)
    c.update({"_id": 3}, {"$inc": {"v": 7}})
    c.delete({"_id": 6})
    c.count({"v": {"$gte": 37}})
    c.find({}, sort={"_id": -1})
    calls = list(admin.steps)
    if move:
        calls.extend(simple_commands("owners_primary", "client.owners_primary", [change(db, SHARD)]).steps)
    calls.extend(in_database(c.calls, db))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))


def in_database(calls, db, rule="client.owners_route"):
    for call in calls:
        fields = call.expect.fields
        events = [{**e, "database": db} for e in fields["events"]]
        yield replace(call, request={**call.request, "database": db},
                      expect=replace(call.expect, fields={**fields, "events": events}),
                      rules=(*call.rules, rule))


def reopen():
    flush = ((*routing.WIRE, "storage.flush", "owners.flush"), {"fsync": 1, "$db": "admin"}, ok())
    yield DataStep(*flush)
    yield Step(*flush, on_member=True)
    for step in (replace(routing.bootstrap().steps[1], reopen_before=True),
                 primary()[1], routing.hello(), listing(), identity(True)):
        yield replace(step, rules=(*step.rules, "owners.restart"))


def recovery():
    """Flush both owned stores, interrupt both, reopen and verify before mutation."""
    steps, models = [], {}
    for owner in (routing.SHARD, SHARD):
        db = "route_reopen_" + owner
        m = models[owner] = Model(db, "ledger", db)
        _, select = assignment(db, owner)
        steps.append(select)
        route(m, {"insert": m.collection, "documents": items(owner)})
        route(m, {"update": m.collection, "updates": [{"q": {"_id": 1}, "u": {"$inc": {"v": 3}}}]})
        route(m, {"delete": m.collection, "deletes": [{"q": {"_id": 7}, "limit": 1}]})
        steps.extend(m.steps)
        m.steps.clear()
        steps.extend(resident(m, owner))
    steps.extend(reopen())

    def mark(step, rule="owners.restart"):
        return replace(step, rules=(*step.rules, rule))

    for owner, m in models.items():
        steps.append(mark(primary_row(m.database, owner)))
        route(m, {"find": m.collection, "sort": {"_id": 1}})
        steps.append(mark(m.steps.pop()))
        steps.extend(map(mark, resident(m, owner)))
    m = models[SHARD]
    route(m, {"insert": m.collection, "documents": [{"_id": 8, "v": 80, "label": SHARD}]})
    route(m, {"find": m.collection, "sort": {"_id": 1}})
    steps.extend(mark(s, "owners.resume") for s in (*m.finish().steps, *resident(m, SHARD)))
    return History("owners_restart", tuple(steps), replica.SHARDS)


def change(db, to):
    require(db.startswith("route_") and to in (SHARD, routing.SHARD), "empty application database")
    return routing.admin("owners.move_primary", {"movePrimary": db, "to": to}, ok())


def transfer():
    db = "route_empty_transfer"
    _, select = assignment(db, routing.SHARD)
    m = Model("owners_transfer", "items", db)
    m.steps.extend((select, primary_row(db, routing.SHARD), change(db, SHARD), primary_row(db, SHARD)))
    route(m, {"insert": m.collection, "documents": items("new-owner")})
    route(m, {"find": m.collection, "sort": {"_id": 1}})
    m.steps.extend(resident(m, SHARD))
    return replace(m.finish(), profile=replica.SHARDS)


def draining():
    rows = registered().members
    states = [replace(row, fields={**row.fields, "draining": True if i else IfPresent(False)})
              for i, row in enumerate(rows)]
    return routing.admin("owners.draining", {"listShards": 1}, ok(shards=Bag(states)))


def ongoing(db=None):
    remaining = Contains({k: Number(int(db is not None and k == "dbs"), True)
                          for k in ("chunks", "dbs", "jumboChunks", "collectionsToMove")})
    return ok(state="ongoing", remaining=remaining, dbsToMove=[db] if db else IfPresent([]),
              collectionsToMove=IfPresent([]))


def drain(*, paused=False):
    request = {"removeShard": SHARD}
    steps = []
    db = "route_only_primary"
    if paused:
        steps.extend((routing.admin("balance.toggle", {"balancerStop": 1}, ok()),
                      routing.admin("balance.status", {"balancerStatus": 1}, ok(mode="off"))))
    else:
        _, select = assignment(db, SHARD)
        steps.extend((select, primary_row(db, SHARD)))
    started = ok(state="started", shard=SHARD, dbsToMove=IfPresent([]) if paused else [db],
                 collectionsToMove=IfPresent([]))
    steps.extend((routing.admin("owners.drain", request, started), draining()))
    completed = ok(state="completed", shard=SHARD)
    if paused:
        poll = routing.admin("owners.wait_balancer", request, ongoing())
        membership = routing.admin("owners.after_poll", {"listShards": 1}, draining().expect)
        steps.extend((routing.admin("balance.status", {"balancerStatus": 1}, ok(mode="off")),
                      PausedDrain(**vars(poll), removed=completed),
                      PausedDrain(**vars(membership), removed=routing.listing().expect),
                      routing.admin("balance.toggle", {"balancerStart": 1}, ok())))
    else:
        steps.extend((routing.admin("balance.toggle", {"balancerStop": 1}, ok()),
                      routing.admin("balance.status", {"balancerStatus": 1}, ok(mode="off")),
                      routing.admin("owners.wait_primary", request, ongoing(db)), primary_row(db, SHARD),
                      draining(), routing.admin("balance.toggle", {"balancerStart": 1}, ok()),
                      change(db, routing.SHARD), primary_row(db, routing.SHARD)))
    finish = routing.admin("owners.after_balance" if paused else "owners.complete", request, completed)
    if paused:
        finish = PausedDrain(**vars(finish), removed=fail(70))
    steps.extend((replace(finish, pending=ongoing()), routing.listing()))
    if not paused:
        m = Model("after_drain", "records", db)
        route(m, {"insert": m.collection, "documents": items("after-drain")})
        route(m, {"find": m.collection, "sort": {"_id": 1}})
        steps.extend(m.finish().steps)
    return History("owners_drain_paused" if paused else "owners_drain", tuple(steps), replica.SHARDS)
