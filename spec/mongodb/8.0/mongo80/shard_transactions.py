"""Router transactions on private databases with known primary shards."""

from dataclasses import replace

from . import owners, replica, routed_txn, routing, transactions
from .client import simple_commands
from .model import Model
from .terms import Bind, Kind, Ref, require


SUITE = "shard-transactions"
RECOVERY = "shard-transaction-recovery"
STATEMENT = "owners.transaction"
FINISH = "owners.transaction_finish"
DRIVER = "client.owners_transaction"
SHARED = "owners.shared_snapshot"
DECIDE = "owners.shared_finish"
TRANSFER = "owners.two_writers"
PUBLISH = "owners.two_decision"
REPEAT = "owners.repeat_decision"
RESTORE = "owners.reopen_transfer"
RETRY = "owners.recover_commit"


def statement(m, owner, request, position, rule=STATEMENT):
    m.issue(request, owner)
    step = m.steps[-1]
    token = Ref("participantToken" + str(position), Kind.DOCUMENT)
    fields = {**step.expect.fields, "recoveryToken": Bind(token.name, token.kind)}
    m.steps[-1] = replace(step, rules=(*step.rules, routed_txn.TOKEN, rule),
                          expect=replace(step.expect, fields=fields))
    return token


def finish(m, owner, token, commit, rule=FINISH):
    m.end(owner, commit)
    step = m.steps[-1]
    m.steps[-1] = replace(step, request={**step.request, "recoveryToken": token},
                          rules=(*step.rules, routed_txn.SEND, rule))


def outside(m, name, *, direct=False, shard=owners.SHARD):
    m.issue(transactions.read(name))
    current = m.steps[-1]
    m.steps[-1] = replace(current, rules=(*current.rules, "owners.route"))
    if direct:
        view = Model(m.name, name, m.databases[name])
        view.state = m.committed[name]
        m.steps.extend(owners.resident(view, shard))


def remote(commit, read_first):
    require(type(commit) is bool and type(read_first) is bool, "transaction choices")
    suffix = ("commit" if commit else "abort") + ("_read" if read_first else "_write")
    db = "route_transaction_" + suffix
    left, right = "debits", "credits"
    m = transactions.Transactions("east_" + suffix, databases={left: db, right: db})
    _, select = owners.assignment(db, owners.SHARD)
    m.steps.extend((select, owners.primary_row(db, owners.SHARD)))
    for name in (left, right):
        m.issue({"insert": name, "documents": [{"_id": 1, "balance": 10}]})
        outside(m, name, direct=True)
    owner = m.session()
    m.begin(owner, level="snapshot")
    operations = [
        {"update": left, "updates": [{"q": {"_id": 1}, "u": {"$inc": {"balance": -3}}}]},
        {"insert": right, "documents": [{"_id": 2, "balance": 3}]},
        transactions.read(left), transactions.read(right)]
    if read_first:
        operations.insert(0, transactions.read(left))
    for i, request in enumerate(operations):
        token = statement(m, owner, request, i)
    for name in (left, right):
        outside(m, name)
    finish(m, owner, token, commit)
    for name in (left, right):
        outside(m, name, direct=True)

    # A fresh transaction on the same session starts from the previous
    # decision. Reuse the remote owner without reusing any token.
    m.begin(owner)
    token = statement(m, owner, transactions.read(right), len(operations))
    finish(m, owner, token, True)
    return replace(m.finish(), profile=replica.SHARDS)


def increment(name, amount):
    return {"update": name, "updates": [{"q": {"_id": 1}, "u": {"$inc": {"balance": amount}}}]}


def pair(label, first):
    require(first in (routing.SHARD, owners.SHARD), "unknown first shard")
    second = owners.SHARD if first == routing.SHARD else routing.SHARD
    shards = {"origin": first, "other": second}
    dbs = {name: "route_" + label + "_" + shard for name, shard in shards.items()}
    m = transactions.Transactions(label, databases=dbs)
    for name, shard in shards.items():
        db = dbs[name]
        _, select = owners.assignment(db, shard)
        m.steps.extend((select, owners.primary_row(db, shard)))
        m.issue({"insert": name, "documents": [{"_id": 1, "balance": 10}]})
        outside(m, name, direct=True, shard=shard)
    return m, shards


def shared(first, outcome):
    require(outcome in ("read", "commit", "abort"), "unknown snapshot outcome")
    m, shards = pair("shared_" + first + "_" + outcome, first)
    session = m.session()
    m.begin(session, level="snapshot")
    statement(m, session, transactions.read("origin"), 0, SHARED)

    # The outsider changes a document the transaction has yet to read.
    # A per-shard snapshot acquired on demand would include this write.
    m.issue(increment("other", 5))
    outside(m, "other")
    operations = [transactions.read("other")]
    if outcome != "read":
        operations.append(increment("origin", -3))
    operations.extend([transactions.read("origin"), transactions.read("other")])
    for i, request in enumerate(operations, 1):
        token = statement(m, session, request, i, SHARED)
    outside(m, "origin")
    finish(m, session, token, outcome != "abort", DECIDE)
    for name, shard in shards.items():
        outside(m, name, direct=True, shard=shard)
    return replace(m.finish(), profile=replica.SHARDS)


def transfer(first, commit, *, restart=False):
    require(type(restart) is bool and (type(commit) is bool or restart and commit is None),
            "transaction decision")
    outcome = "commit" if commit else "abort" if commit is False else "open"
    label = "transfer_" + first + "_" + outcome + ("_restart" if restart else "")
    m, shards = pair(label, first)
    session = m.session()
    m.begin(session, level="snapshot")
    operations = [increment("origin", -3), increment("other", 3),
                  transactions.read("origin"), transactions.read("other")]
    for i, request in enumerate(operations):
        token = statement(m, session, request, i, TRANSFER)
    for name in shards:
        outside(m, name)
    if commit is not None:
        finish(m, session, token, commit, PUBLISH)
        terminal = m.steps[-1]
    if restart:
        # A private view without a terminal command is lost on process exit.
        if commit is None:
            require(m.pending.pop(session).written == set(shards), "both participants wrote")
        keep = (session.name, token.name) if commit else (session.name,)
        m.steps.extend(replace(s, preserve=keep) if s.reopen_before else s for s in owners.reopen())
        for name, shard in shards.items():
            m.steps.append(owners.primary_row(m.databases[name], shard))
    offset = len(m.steps)
    for name, shard in shards.items():
        outside(m, name, direct=True, shard=shard)
    if commit:
        retry = {**terminal.request, "writeConcern": {"w": "majority", "wtimeout": 10000}}
        rules = (*terminal.rules, REPEAT) + ((RETRY,) if restart else ())
        m.steps.append(replace(terminal, rules=rules, request=retry))
        for name, shard in shards.items():
            outside(m, name, direct=True, shard=shard)
    if restart:
        for i in range(offset, len(m.steps)):
            step = m.steps[i]
            if step.command == "find":
                m.steps[i] = replace(step, rules=(*step.rules, RESTORE))
    return replace(m.finish(), profile=replica.SHARDS)


def recovery():
    return [transfer(first, decision, restart=True)
            for first in (routing.SHARD, owners.SHARD) for decision in (None, False, True)]


def histories():
    return ([remote(commit, read) for commit in (True, False) for read in (True, False)]
            + [shared(first, outcome) for first in (routing.SHARD, owners.SHARD)
               for outcome in ("read", "commit", "abort")]
            + [transfer(first, commit) for first in (routing.SHARD, owners.SHARD)
               for commit in (True, False)])


def client(commit):
    base = routed_txn.client(commit)
    db = "route_driver_remote_" + ("commit" if commit else "abort")
    _, select = owners.assignment(db, owners.SHARD)
    steps = list(simple_commands("participant", "client.owners_assign", [select]).steps)
    for call in base.steps:
        if call.command in ("create", "insert", "find"):
            event, = call.expect.fields["events"]
            fields = {**call.expect.fields, "events": [{**event, "database": db}]}
            call = replace(call, request={**call.request, "database": db},
                           expect=replace(call.expect, fields=fields), rules=(*call.rules, DRIVER))
        steps.append(call)
    return replace(base, name="driver-participant-" + db, steps=tuple(steps), profile=replica.SHARDS)


def clients():
    return [client(commit) for commit in (True, False)]
