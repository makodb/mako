"""A sharded $lookup can enlist a second transaction participant in MongoDB 8.0."""

from copy import deepcopy
from dataclasses import replace

from . import commit_counts, owners, partitions, placement, placement_versions, replica, routing
from . import routed_txn, sample_markers, shard_statistics, shard_transactions, transactions
from .client import Client, simple_commands
from .model import Model
from .terms import Advanced, Bind, Contains, IfPresent, Kind, Number, Ref, ok, require
from .transaction_client import TransactionClient

SUITE = "transaction-lookup"
LOCAL = "accounts"
FOREIGN = "items"
CLOCK = Ref("lookupAt", Kind.LOGICAL_TIME)
TERM = Ref("eastTerm", Kind.POSITIVE_INT64)
SPLIT = 0
REMOTE_IDS = (1, 7)
LOCAL_IDS = (-7, -1)
CASES = ("local", "read", "existing", "writer", "both", "abort")
PARTICIPANTS = "additionalParticipants"
INTERNAL = (PARTICIPANTS, "readOnly", "lastCommittedOpTime")


def data(step):
    return owners.DataStep(step.rules, step.request, step.expect)


def setup(label, *, direct=False):
    db = "route_lookup_" + label
    m = transactions.Transactions("lookup_" + label, databases={LOCAL: db, FOREIGN: db})
    primary, assign = owners.assignment(db, routing.SHARD)
    m.steps.extend([assign, owners.primary_row(db, primary),
                    routing.admin("chunk.quiesce", {"balancerStop": 1}, ok())])
    if direct:
        hello = sample_markers.internal_client()
        m.steps.extend([hello, data(hello)])
    # One local chunk. Its two rows either target the local foreign
    # range or the remote one. Only the foreign collection is split.
    ns = db + "." + LOCAL
    m.steps.append(routing.admin("enlist.local", {"shardCollection": ns, "key": placement.RANGE}, ok()))
    keys = LOCAL_IDS if label == "local" else REMOTE_IDS
    accounts = [{"_id": i, "code": key, "amount": 10} for i, key in enumerate(keys)]
    m.issue({"insert": LOCAL, "documents": accounts})
    m.issue({"insert": FOREIGN, "documents": [partitions.row(k) for k in (*LOCAL_IDS, *REMOTE_IDS)]})
    view = Model(m.name, FOREIGN, db)
    view.state = m.committed[FOREIGN]
    chunks = partitions.Intervals(primary)
    ns = db + "." + FOREIGN
    view.steps.append(routing.admin("partition.begin", {"shardCollection": ns, "key": {"_id": 1}}, ok()))
    partitions.catalog(view, chunks, initial=True)
    chunks.split(SPLIT)
    view.steps.append(routing.admin("enlist.cut", {"split": ns, "middle": {"_id": SPLIT}}, ok()))
    selector, accepted = chunks.move(owners.SHARD, point=REMOTE_IDS[0])
    require(accepted, "move foreign positive interval")
    move = {"moveChunk": ns, "to": owners.SHARD, **selector, "_waitForDelete": True}
    view.steps.append(routing.admin("enlist.move", move, ok()))
    partitions.catalog(view, chunks)
    partitions.resident(view, chunks)
    m.steps.extend(view.steps)
    # Establish routing for both namespaces before transaction start.
    m.issue(transactions.read(FOREIGN))
    m.issue(transactions.read(LOCAL))
    m.issue(join())
    return m, chunks


def join():
    fields = {"from": FOREIGN, "localField": "code", "foreignField": "_id", "as": "items"}
    return {"aggregate": LOCAL, "pipeline": [{"$lookup": fields}, {"$sort": {"_id": 1}}], "cursor": {}}


def update(coll, amount):
    # Both criteria target a single known chunk and an existing row.
    local = coll == LOCAL
    key = {"code": REMOTE_IDS[0]} if local else {"_id": REMOTE_IDS[0]}
    field = "amount" if local else "rank"
    return {"update": coll, "updates": [{"q": key, "u": {"$inc": {field: amount}}}]}


def counts(phase, participants, outcome):
    """Participant counts can have other contributors. Keep commit type deltas exact."""
    require(phase in ("before", "joined", "after"), "sample phase")
    initial = phase == "before"
    decision = outcome if phase == "after" else None
    fields = {"commitTypes": commit_counts.categories(initial, decision)}
    for field in ("totalContactedParticipants", "totalParticipantsAtCommit"):
        ref = Ref(field, Kind.COUNTER)
        if initial:
            fields[field] = Bind(ref.name, ref.kind)
        elif field == "totalContactedParticipants" or decision:
            fields[field] = Advanced(ref, participants)
        else:
            fields[field] = ref
    return shard_statistics.status(("enlist.counters",), fields)


def decision(participants, outcome):
    """Check the selected successful commit separately from other router activity."""
    require(outcome in ("singleShard", "singleWriteShard", "readOnly", "twoPhaseCommit"),
            "join commit category")
    require(type(participants) is int and participants == (1 if outcome == "singleShard" else 2),
            "join participant count")
    success = commit_counts.counter(outcome + "successful", False, 1)
    fields = {"commitTypes": Contains({outcome: Contains({"successful": success})}),
              "totalParticipantsAtCommit": Advanced(Ref("totalParticipantsAtCommit", Kind.COUNTER), participants)}
    return shard_statistics.status(("enlist.decision",), fields)


def verify(m, chunks):
    # Read both namespaces via the router, then check storage on the two members.
    m.issue(join())
    for name in (LOCAL, FOREIGN):
        m.issue(transactions.read(name))
        view = Model(m.name, name, m.databases[name])
        view.state = m.committed[name]
        if name == LOCAL:
            m.steps.extend(owners.resident(view, routing.SHARD))
        else:
            partitions.resident(view, chunks)
            m.steps.extend(view.steps)


def routed(case):
    require(case in CASES, "transaction lookups")
    m, chunks = setup(case)
    session = m.session()
    size = 1 if case == "local" else 2
    actions = {
        "local": ([], "singleShard"), "read": ([], "readOnly"),
        "existing": ([FOREIGN], "singleWriteShard"), "writer": ([LOCAL], "singleWriteShard"),
        "both": ([FOREIGN, LOCAL], "twoPhaseCommit"), "abort": ([FOREIGN, LOCAL], None),
    }
    changes, outcome = actions[case]
    m.steps.append(counts("before", size, outcome))
    m.begin(session, level="snapshot")
    for i, coll in enumerate(changes):
        shard_transactions.statement(m, session, update(coll, 3), i, "enlist.write")

    def lookup(position):
        token = shard_transactions.statement(m, session, join(), position, "enlist.lookup")
        step = m.steps[-1]
        reply = replace(step.expect, absent=(*step.expect.absent, *INTERNAL))
        m.steps[-1] = replace(step, expect=reply, rules=(*step.rules, "shared.no_forward"))
        return token

    token = lookup(len(changes))
    m.steps.append(counts("joined", size, outcome))
    if case == "read":
        # The old version must remain visible on both visits to the foreign
        # shard, even when a later committed write is visible outside.
        m.issue(update(FOREIGN, 5))
        m.issue(join())
        token = lookup(1)
    shard_transactions.finish(m, session, token, outcome is not None, "enlist.finish")
    m.steps.append(counts("after", size, outcome))
    if outcome:
        m.steps.append(decision(size, outcome))
    verify(m, chunks)
    return replace(m.finish(), profile=replica.SHARDS)


def internal():
    m, chunks = setup("metadata", direct=True)
    db = m.databases[LOCAL]
    ns = db + "." + LOCAL
    catalog = []
    version = placement_versions.collection_version(catalog, ns, "lookupLocal")
    m.steps.extend(replace(s, rules=(*routing.WIRE, "enlist.catalog")) for s in catalog)
    status = ok(myState=1, set=owners.SET, term=Bind(TERM.name, TERM.kind))
    m.steps.append(data(routing.admin("enlist.term", {"replSetGetStatus": 1}, status)))
    # Select the time outside the transaction. A finite snapshot read
    # should recover exactly the earlier local rows and a reusable clock.
    m.issue(transactions.read(LOCAL))
    outer = m.steps[-1]
    before = outer.expect.fields["cursor"]
    clock = replace(before, fields={**before.fields, "atClusterTime": Bind(CLOCK.name, CLOCK.kind)})
    m.steps[-1] = replace(outer, request={**outer.request, "readConcern": {"level": "snapshot"}},
                          rules=(*outer.rules, "enlist.time"), expect=ok(cursor=clock))
    session = m.session()
    m.begin(session, level="snapshot")
    m.issue(join(), session)
    direct = m.steps[-1]
    options = {"fromMongos": True, "shardVersion": version, "coordinator": True,
               "readConcern": {"level": "snapshot", "atClusterTime": CLOCK}}
    remote = Contains({"shardId": owners.SHARD, "readOnly": True, "term": IfPresent(TERM)})
    fields = {**direct.expect.fields, "readOnly": True, PARTICIPANTS: [remote]}
    m.steps[-1] = replace(direct, request={**direct.request, **options}, on_member=True,
                          expect=replace(direct.expect, fields=fields),
                          rules=(*direct.rules, "enlist.internal"))
    # Finish both read-only participants on the same transaction identity.
    m.end(session, True)
    end = m.steps.pop()
    m.steps.extend([data(replace(end, rules=(*end.rules, "enlist.resolve"))),
                    replace(end, on_member=True, rules=(*end.rules, "enlist.resolve"))])
    verify(m, chunks)
    # These resident reads share connections that already completed an
    # internal handshake. Cluster peers send an explicit read concern.
    plan = m.finish()
    steps = []
    probed = False
    for step in plan.steps:
        if step.command == "find" and (step.on_member or type(step) is owners.DataStep):
            local = replace(step, request={**step.request, "readConcern": {"level": "local"}},
                            rules=(*step.rules, "enlist.resident"))
            if not probed:
                error = Contains({"ok": Number(0), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
                steps.extend([local, replace(step, rules=(*routing.WIRE, "enlist.concern"), expect=error)])
                probed = True
            step = local
        steps.append(step)
    return replace(plan, steps=tuple(steps), profile=replica.SHARDS)


def histories():
    return [*(routed(case) for case in CASES), internal()]


def client(case):
    """Observe a fresh join, an existing writer or both writers through libmongoc."""
    require(case in ("read", "existing", "writer", "both", "abort"), "C lookup profile")
    model, _ = setup("driver_" + case)
    db = model.databases[LOCAL]
    c = TransactionClient("lookup_" + case, start=False)
    seed = {name: Client(name) for name in (LOCAL, FOREIGN)}
    for name, collection in seed.items():
        collection.collection = name
    for step in model.steps:
        if step.command in ("enableSharding", "balancerStop", "shardCollection", "split", "moveChunk"):
            c.calls.extend(simple_commands("layout", "client.enlist_layout", [step]).steps)
        elif step.command == "insert":
            target = seed[step.request["insert"]]
            target.insert(step.request["documents"], many=True)
            c.calls.extend(owners.in_database(target.calls, db))
    original = {name: deepcopy(target.data) for name, target in seed.items()}
    state = deepcopy(original)

    def joined(client, values):
        client.collection = LOCAL
        client.data = values[LOCAL]
        client.aggregate(join()["pipeline"], sources={FOREIGN: list(values[FOREIGN].values())})
        return next(owners.in_database((client.calls.pop(),), db, "client.enlist_lookup"))

    c.calls.append(joined(seed[LOCAL], original))
    c.start(causalConsistency=False)
    routed_txn.owner(c, False)
    c.begin(level="snapshot", w="majority")
    c.inspect()
    changed = {"read": (), "existing": (FOREIGN,), "writer": (LOCAL,),
               "both": (FOREIGN, LOCAL), "abort": (FOREIGN, LOCAL)}[case]
    for i, name in enumerate(changed, 1):
        c.data, c.collection = state[name], name
        change, = update(name, 3)["updates"]
        c.update(change["q"], change["u"])
        state[name] = c.data
        update_call, = owners.in_database([c.calls.pop()], db)
        token = Ref("updateToken" + str(i), Kind.DOCUMENT)
        c.calls.append(routed_txn.observe(update_call, i, first=i == 1, token=token))
        routed_txn.owner(c, True)
    i = len(changed) + 1
    latest = Ref("lookupRecovery", Kind.DOCUMENT)
    c.calls.append(routed_txn.observe(joined(c, state), i, first=i == 1, token=latest))
    routed_txn.owner(c, True)
    c.inspect()
    commit = case != "abort"
    c.complete(commit)
    c.calls[-1] = routed_txn.observe(c.calls[-1], i + 1, use=latest)
    c.inspect()
    routed_txn.owner(c, commit)
    c.end()
    c.calls.append(joined(seed[LOCAL], state if commit else original))
    return replace(c.finish(), profile=replica.SHARDS)


def clients():
    return [client(case) for case in CASES if case != "local"]
