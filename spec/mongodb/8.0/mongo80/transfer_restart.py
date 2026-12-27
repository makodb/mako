"""Recovery after dispatching a majority commit without reading the reply."""

from copy import deepcopy
from dataclasses import replace

from . import owners, replica, routed_txn, routing, shard_transactions as tx, transactions
from .terms import Bind, Contains, InterruptCommit, Kind, Long, OneOf, Ref, Step, ok, require


SUITE = "transfer-restart"
SINGLE = "transfer-member-restart"
MEMBERS = ("config", "data")
DELAYS_MS = (0, 2, 15)
DISPATCH = "owners.dispatch_commit"
DISPATCH_ONE = "owners.dispatch_single"
RESTART_ONE = "owners.restart_single"
IDENTITY = "owners.member_identity"
SETTLED = "owners.settled"
SETTLED_ONE = "owners.settle_single"
ATOMIC = "owners.atomic_recovery"
CHOICE = "transferRecovery"
# Additional premises for the private durable Mako experiment. None is
# inferred from elapsed time or a request sent to an ordinary deployment.
BOUNDARIES = ("prepared", "decided", "confirmed")


def expected_after(notifications, member="both", resumed=()):
    """Select an atomic outcome only with proof of the exact stop point."""
    require(type(notifications) is tuple and 1 <= len(notifications) <= len(BOUNDARIES)
            and notifications == BOUNDARIES[:len(notifications)], "ordered durable commit notifications")
    require(member in (*MEMBERS, "both") and type(resumed) is tuple, "bounded member interruption")
    if member == "data":
        # The coordinator never left the protocol. Hold it while the data
        # member restarts and require the remaining decision and receipt.
        require(notifications + resumed == BOUNDARIES, "live coordinator must reach confirmation")
        return "transferred"
    require(not resumed, "an interrupted coordinator cannot resume")
    # A private vote without a decision is abandoned under presumed abort.
    # A durable commit is binding, even before the second owner publishes.
    return "unchanged" if len(notifications) == 1 else "transferred"


def identity(member, *, restarted=None):
    require(member in MEMBERS and (restarted is None or restarted in MEMBERS), "one private voter")
    name = member + "Process"
    if restarted is None:
        process = Bind(name, Kind.OBJECT_ID, fresh=True)
    elif member == restarted:
        process = Bind("replacement", Kind.OBJECT_ID, fresh=True)
    else:
        process = Ref(name, Kind.OBJECT_ID)
    version = Contains({"processId": process, "counter": Kind.COUNTER})
    role = Step if member == "config" else owners.DataStep
    return role((*routing.WIRE, IDENTITY), {"hello": 1, "$db": "admin"},
                ok(isWritablePrimary=True, topologyVersion=version), on_member=member == "config")


def resolution(shard, rule=SETTLED):
    require(shard in (routing.SHARD, owners.SHARD), "known participant")
    result = ok(transactions=Contains({"currentPrepared": Long(0)}))
    waiting = ok(transactions=Contains({"currentPrepared": Long(1)}))
    cls = owners.DataStep if shard == owners.SHARD else Step
    return cls((*routing.WIRE, rule), {"serverStatus": 1, "$db": "admin"}, result,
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


def interrupted(first, delay, member="both"):
    require(type(delay) is int and delay in DELAYS_MS, "fixed interruption delay")
    require(type(member) is str and member in ("both", *MEMBERS), "known interruption target")
    single = member in MEMBERS
    label = "interrupted_" + first + "_" + str(delay)
    m, shards = tx.pair(label + "_" + member if single else label, first)
    session = m.session()
    m.begin(session, level="snapshot")
    for i, (name, amount) in enumerate(zip(shards, (-3, 3), strict=True)):
        tx.statement(m, session, tx.increment(name, amount), i, tx.TRANSFER)
    for i, name in enumerate(shards):
        token = tx.statement(m, session, transactions.read(name), i + 2, tx.TRANSFER)
    for name in shards:
        tx.outside(m, name)
    data, config, *reopen = owners.reopen()
    preserve = (session.name,)
    if single:
        m.steps.extend(identity(role) for role in MEMBERS)
        preserve += tuple(role + "Process" for role in MEMBERS)
    m.steps.extend((data, config))

    # Derive the two complete alternatives from the same private state.
    # No observation of either target selects the expected balances.
    aborted = deepcopy(m)
    tx.finish(aborted, session, token, False, tx.PUBLISH)
    tx.finish(m, session, token, True, tx.PUBLISH)
    commit = m.steps.pop()
    dispatch = DISPATCH_ONE if single else DISPATCH
    m.steps.append(Step(("wire.body", routed_txn.SEND, dispatch), commit.request, InterruptCommit(delay, member)))
    for step in reopen:
        if single:
            step = replace(step, rules=tuple(RESTART_ONE if r == "owners.restart" else r for r in step.rules))
        m.steps.append(replace(step, preserve=preserve) if step.reopen_before else step)
    if single:
        m.steps.extend(identity(role, restarted=member) for role in MEMBERS)
    for name, shard in shards.items():
        m.steps.extend((owners.primary_row(m.databases[name], shard),
                        resolution(shard, SETTLED_ONE if single else SETTLED)))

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


def single_member():
    return [interrupted(first, delay, member) for first in (routing.SHARD, owners.SHARD)
            for member in MEMBERS for delay in DELAYS_MS]


def barrier_member(plan):
    cuts = [step.expect for step in plan.steps if type(step.expect) is InterruptCommit]
    require(len(cuts) == 1 and cuts[0].delay_ms == 0 and cuts[0].member in ("both", *MEMBERS),
            "one zero-delay interruption at a known barrier")
    return cuts[0].member
