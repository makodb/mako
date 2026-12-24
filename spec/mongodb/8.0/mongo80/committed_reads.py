"""A transaction's initial read can precede the majority commit point."""

from dataclasses import replace

from . import read_isolation as reads, replica, sessions, voters
from .placement import cursor
from .terms import Contains, History, Long, OneOf, fail, ok, require


def deadline():
    """Two disjoint commit error envelopes specified by the convenient transaction API."""
    error = {**fail(50).fields, "codeName": "MaxTimeMSExpired"}
    command = Contains(error, ("writeErrors", "writeConcernError"))
    detail = Contains({k: v for k, v in error.items() if k != "ok"})
    concern = Contains({**ok().fields, "writeConcernError": detail}, ("writeErrors", "code", "codeName", "errmsg"))
    return OneOf((command, concern))


def history(level):
    require(level in ("snapshot", "majority"), "one documented read-only transaction level")
    steps = list(reads.baseline())
    owner = sessions.Sessions("committed_" + level)
    session = owner.start()
    steps.append(voters.MemberStep(**vars(owner.model.steps.pop())))
    # Bind the replicated operation's timestamp as well as the reply's logical clock.
    write = reads.insert(reads.LOCAL)
    fields = {**write.expect.fields, "opTime": Contains({"ts": reads.LOCAL})}
    steps.append(reads.pause(replace(write, rules=(*write.rules, "isolation.txn_time"),
                                     expect=replace(write.expect, fields=fields))))
    steps.append(reads.read("find", "isolation.wait_majority", None, level="majority", after=reads.LOCAL))
    for n, rows in ((1, reads.AFTER), (2, reads.FINAL)):
        if n == 2:
            # Complete replication before starting another transaction with the same causal floor.
            steps.append(reads.resume(reads.insert(reads.ACK)))
            steps.append(reads.read("find", "isolation.barrier", reads.FINAL, level="majority", after=reads.ACK))
        txn = {"lsid": {"id": session}, "txnNumber": Long(n), "autocommit": False}
        rc = {"level": level, "afterClusterTime": reads.LOCAL}
        cmd = {"find": reads.COLL, "filter": {}, "sort": {"_id": 1}, **txn, "readConcern": rc,
               "startTransaction": True, "maxTimeMS": 15000, "$db": voters.DB}
        steps.append(voters.MemberStep((*voters.WIRE, "isolation.txn_read"), cmd, cursor(rows, reads.NS)))
        commit = {"commitTransaction": 1, **txn, "writeConcern": {"w": "majority"},
                  "maxTimeMS": 1000 if n == 1 else 15000, "$db": "admin"}
        if n == 1:
            result = deadline()
            rule = "isolation.txn_wait"
        else:
            result, rule = ok(), "isolation.txn_commit"
        steps.append(voters.MemberStep((*voters.WIRE, rule), commit, result))
        steps.append(reads.read("find", "isolation.local", rows, level="local"))
    owner.manage("endSessions", session)
    steps.append(voters.MemberStep(**vars(owner.model.steps.pop())))
    for role in voters.ROLES[1:]:
        steps.append(reads.read("find", "isolation.barrier", reads.FINAL, role=role,
                                level="majority", after=reads.ACK))
    return History("voter_committed_" + level, tuple(steps), replica.VOTERS)


def histories():
    return [history(level) for level in ("majority", "snapshot")]
