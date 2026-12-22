"""Transaction counters on the router and the two participating members."""

from dataclasses import replace

from . import owners, replica, routing, shard_transactions as tx, transactions
from .terms import Bind, Contains, Increment, Kind, Long, Metric, Ref, Step, ok, require


SUITE = "shard-statistics"
LIFETIME = "owners.router_counters"
TYPES = "owners.router_types"
VOTES = "owners.prepared"
MEASURED = "owners.measured"
# Each position names a participant in contact order. A true value
# denotes one successful write. The other participants are readers.
CASES = {
    "singleShard": (True,),
    "readOnly": (False, False),
    "singleWriteShard": (True, False),
    "twoPhaseCommit": (True, True),
    "abort": (True, True),
}
CATEGORIES = ("noShards", "singleShard", "singleWriteShard", "readOnly", "twoPhaseCommit", "recoverWithToken")


def counter(name, baseline, amount):
    require(type(amount) is int and amount >= 0 and (not baseline or not amount), "counter delta")
    return Bind(name, Kind.COUNTER) if baseline else Increment(Ref(name, Kind.COUNTER), amount)


def status(rules, fields, shard=None):
    request = {"serverStatus": 1, "$db": "admin"}
    args = ((*routing.WIRE, *rules), request, ok(transactions=Contains(fields)))
    if shard == owners.SHARD:
        return owners.DataStep(*args)
    return Step(*args, on_member=shard == routing.SHARD)


def router(contacted=0, outcome=None):
    require(type(contacted) is int and contacted in (0, 1, 2), "known participants")
    require(outcome is None or outcome in CASES and len(CASES[outcome]) == contacted, "terminal participants")
    baseline = not contacted
    commit = outcome not in (None, "abort")
    opened = int(bool(contacted) and outcome is None)
    changes = {"currentOpen": opened, "currentActive": 0, "currentInactive": opened,
               "totalStarted": int(not baseline), "totalCommitted": int(commit),
               "totalAborted": int(outcome == "abort"), "totalContactedParticipants": contacted,
               "totalParticipantsAtCommit": contacted if commit else 0}
    fields = {key: counter(key, baseline, delta) for key, delta in changes.items()}
    # The pre-commit statements are all targeted to exactly one shard.
    # Commit itself can involve additional internal network requests.
    if outcome is None:
        fields["totalRequestsTargeted"] = counter("requests", baseline, contacted)
    else:
        fields["totalRequestsTargeted"] = Metric(Ref("requests", Kind.COUNTER))
    types = {}
    for name in CATEGORIES:
        chosen = int(name == outcome)
        elapsed = (Metric(Ref(name + "Micros", Kind.COUNTER)) if chosen else
                   counter(name + "Micros", baseline, 0))
        summary = {k: counter(name + k, baseline, chosen) for k in ("initiated", "successful")}
        types[name] = Contains({**summary, "successfulDurationMicros": elapsed})
    return status((LIFETIME, TYPES), {**fields, "commitTypes": Contains(types)})


def member(shard, outcome=None):
    require(shard in (owners.SHARD, routing.SHARD) and (outcome is None or outcome in CASES), "member sample")
    delta = int(outcome == "twoPhaseCommit")
    fields = {key: counter(shard + key, outcome is None, amount)
              for key, amount in (("totalPrepared", delta), ("totalPreparedThenCommitted", delta),
                                  ("totalPreparedThenAborted", 0))}
    return status((VOTES,), {**fields, "currentPrepared": Long(0)}, shard)


def sample(first, outcome):
    require(outcome in CASES, "known transaction type")
    m, shards = tx.pair("metrics_" + first + "_" + outcome, first)
    session = m.session()
    m.steps.extend(member(s) for s in shards.values())
    m.steps.append(router())
    m.begin(session, level="snapshot")
    writes = CASES[outcome]
    for i, write in enumerate(writes):
        name = ("origin", "other")[i]
        op = tx.increment(name, (-3, 3)[i]) if write else transactions.read(name)
        token = tx.statement(m, session, op, i, MEASURED)
        m.steps.append(router(i + 1))
    tx.finish(m, session, token, outcome != "abort", MEASURED)
    m.steps.append(router(len(writes), outcome))
    for name, shard in shards.items():
        tx.outside(m, name, direct=True, shard=shard)
        m.steps.append(member(shard, outcome))
    return replace(m.finish(), profile=replica.SHARDS)


def histories():
    return [sample(first, outcome) for first in (routing.SHARD, owners.SHARD) for outcome in CASES]
