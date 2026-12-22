"""Recovery after dispatching a majority commit without reading the reply."""

from copy import deepcopy
from dataclasses import replace

from . import owners, replica, routed_txn, routing, shard_transactions as tx, transactions
from .terms import Contains, InterruptCommit, Kind, Long, OneOf, Step, ok, require


SUITE = "transfer-restart"
DELAYS_MS = (0, 2, 15)
DISPATCH = "owners.dispatch_commit"
SETTLED = "owners.settled"
ATOMIC = "owners.atomic_recovery"
CHOICE = "transferRecovery"
# Additional premises for the private durable Mako experiment. None is
# inferred from elapsed time or a request sent to an ordinary deployment.
BOUNDARIES = ("prepared", "decided", "confirmed")


def expected_after(notifications):
    """Select an atomic outcome only with proof of the exact stop point."""
    require(type(notifications) is tuple and 1 <= len(notifications) <= len(BOUNDARIES)
            and notifications == BOUNDARIES[:len(notifications)], "ordered durable commit notifications")
    # A private vote without a decision is abandoned under presumed abort.
    # A durable commit is binding, even before the second owner publishes.
    return "unchanged" if len(notifications) == 1 else "transferred"


def resolution(shard):
    require(shard in (routing.SHARD, owners.SHARD), "known participant")
    result = ok(transactions=Contains({"currentPrepared": Long(0)}))
    waiting = ok(transactions=Contains({"currentPrepared": Long(1)}))
    cls = owners.DataStep if shard == owners.SHARD else Step
    return cls((*routing.WIRE, SETTLED), {"serverStatus": 1, "$db": "admin"}, result,
               pending=waiting, on_member=shard == routing.SHARD)


def read_pair(m, shards):
    reader = m.session()
    m.begin(reader, level="snapshot")
    reads = []
    for name in shards:
        m.issue(transactions.read(name), reader)
        step = m.steps.pop()
        fields = {**step.expect.fields, "recoveryToken": Kind.DOCUMENT}
        reads.append(replace(step, rules=(*step.rules, routed_txn.TOKEN, ATOMIC),
                             expect=replace(step.expect, fields=fields)))
    return reader, reads


def interrupted(first, delay):
    require(type(delay) is int and delay in DELAYS_MS, "fixed interruption delay")
    m, shards = tx.pair("interrupted_" + first + "_" + str(delay), first)
    session = m.session()
    m.begin(session, level="snapshot")
    for i, (name, amount) in enumerate(zip(shards, (-3, 3), strict=True)):
        tx.statement(m, session, tx.increment(name, amount), i, tx.TRANSFER)
    for i, name in enumerate(shards):
        token = tx.statement(m, session, transactions.read(name), i + 2, tx.TRANSFER)
    for name in shards:
        tx.outside(m, name)
    data, config, *reopen = owners.reopen()
    m.steps.extend((data, config))

    # Derive the two complete alternatives from the same private state.
    # No observation of either target selects the expected balances.
    aborted = deepcopy(m)
    tx.finish(aborted, session, token, False, tx.PUBLISH)
    tx.finish(m, session, token, True, tx.PUBLISH)
    commit = m.steps.pop()
    m.steps.append(Step(("wire.body", routed_txn.SEND, DISPATCH), commit.request, InterruptCommit(delay)))
    for step in reopen:
        m.steps.append(replace(step, preserve=(session.name,)) if step.reopen_before else step)
    for name, shard in shards.items():
        m.steps.extend((owners.primary_row(m.databases[name], shard), resolution(shard)))

    _, unchanged = read_pair(aborted, shards)
    reader, published = read_pair(m, shards)
    for old, new in zip(unchanged, published, strict=True):
        require(old.request == new.request and old.expect != new.expect, "distinct snapshot outcomes")
        m.steps.append(replace(new, expect=OneOf((old.expect, new.expect), agreement=CHOICE)))
    # Bind the latest recovery token outside the two ground alternatives.
    # Both branches produce an empty result for this final statement.
    last = tx.statement(m, reader, {"find": "origin", "filter": {"_id": 2}}, 4, ATOMIC)
    tx.finish(m, reader, last, True, ATOMIC)
    return replace(m.finish(), profile=replica.SHARDS)


def histories():
    return [interrupted(first, delay) for first in (routing.SHARD, owners.SHARD) for delay in DELAYS_MS]
