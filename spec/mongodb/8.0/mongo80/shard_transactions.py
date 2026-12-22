"""Transactions through a router whose sole participant owns a remote database."""

from dataclasses import replace

from . import owners, replica, routed_txn, transactions
from .client import simple_commands
from .model import Model
from .terms import Bind, Kind, Ref, require


SUITE = "shard-transactions"
STATEMENT = "owners.transaction"
FINISH = "owners.transaction_finish"
DRIVER = "client.owners_transaction"


def statement(m, owner, request, position):
    m.issue(request, owner)
    step = m.steps[-1]
    token = Ref("participantToken" + str(position), Kind.DOCUMENT)
    fields = {**step.expect.fields, "recoveryToken": Bind(token.name, token.kind)}
    m.steps[-1] = replace(step, rules=(*step.rules, routed_txn.TOKEN, STATEMENT),
                          expect=replace(step.expect, fields=fields))
    return token


def finish(m, owner, token, commit):
    m.end(owner, commit)
    step = m.steps[-1]
    m.steps[-1] = replace(step, request={**step.request, "recoveryToken": token},
                          rules=(*step.rules, routed_txn.SEND, FINISH))


def outside(m, name, *, direct=False):
    m.issue(transactions.read(name))
    current = m.steps[-1]
    m.steps[-1] = replace(current, rules=(*current.rules, "owners.route"))
    if direct:
        view = Model(m.name, name, m.databases[name])
        view.state = m.committed[name]
        m.steps.extend(owners.resident(view, owners.SHARD))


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


def histories():
    return [remote(commit, read) for commit in (True, False) for read in (True, False)]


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
