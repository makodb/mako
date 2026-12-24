"""Prepare a private write solely to exercise the published transaction interface."""

from dataclasses import replace

from . import replica
from .child_sessions import COLL, DOC, PARENT, SID, end, local, read, start
from .routing import admin
from .terms import Bind, Contains, History, Kind, Long, OneOf, Ref, Timestamp, fail, ok, require

SUITE = "prepared"
SETUP = "prepareTransaction"
AUTHORITY = "prepared.setup"
TS = Ref("preparedAt", Kind.LOGICAL_TIME)
IDENTITY = {"id": SID}
FIELDS = {"lsid": IDENTITY, "txnNumber": Long(1), "autocommit": False}
MAJORITY = {"w": "majority"}


def setup(repeat=False):
    value = TS if repeat else Bind(TS.name, TS.kind)
    return admin(AUTHORITY, {SETUP: 1, **FIELDS, "writeConcern": MAJORITY}, ok(prepareTimestamp=value))


def begin(db):
    yield start()
    yield local(db, "prepared.begin", {"create": COLL, "writeConcern": MAJORITY}, ok())
    body = {"insert": COLL, "documents": [DOC], **FIELDS, "startTransaction": True}
    yield local(db, "prepared.begin", body, ok(n=1))
    yield read(db, False)
    cursor = Contains({"ns": db + "." + COLL, "id": Long(0), "firstBatch": [DOC]})
    yield local(db, "prepared.begin", {"find": COLL, **FIELDS}, ok(cursor=cursor))


def abort(expected=None):
    return admin("prepared.abort", {"abortTransaction": 1, **FIELDS}, expected or ok())


def withheld(db):
    for command in ({"aggregate": COLL, "pipeline": [{"$match": {}}], "cursor": {}},
                    {"distinct": COLL, "key": "_id"}, {"find": COLL},
                    {"findAndModify": COLL, "query": DOC, "remove": True},
                    {"delete": COLL, "deletes": [{"q": DOC, "limit": 1}]},
                    {"insert": COLL, "documents": [{"_id": 2}]},
                    {"update": COLL, "updates": [{"q": DOC, "u": {"$set": {"x": 1}}}]}):
        detail = {**fail(267).fields, "codeName": "PreparedTransactionInProgress"}
        if next(iter(command)) in ("delete", "insert", "update"):
            detail["errorLabels"] = ["TransientTransactionError"]
        yield local(db, "prepared.frozen", {**command, **FIELDS}, Contains(detail))


def schedule(name, steps):
    if not any(s.command == SETUP for s in steps):
        return History(name, steps, "replica")
    # Let the router create metadata. All session work then uses the
    # directly connected primary of this deployment's only shard.
    return History(name, tuple(replace(s, on_member=s.command != "create") for s in steps), replica.ROUTER)


def case(action):
    db = "prepared_" + action
    steps = [*begin(db), setup()]
    if action in ("abort", "repeat", "frozen"):
        if action == "repeat":
            steps.append(setup(True))
        if action == "frozen":
            steps.extend(withheld(db))
        steps.append(abort())
        publish = False
    else:
        require(action in ("commit", "kill", "all", "pattern"), "prepared commit action")
        if action == "kill":
            steps.append(admin("prepared.keep", {"killSessions": [IDENTITY]}, ok()))
        elif action == "all":
            steps.append(admin("prepared.keep", {"killAllSessions": []}, ok()))
        elif action == "pattern":
            steps.append(admin("prepared.keep", {"killAllSessionsByPattern": [{"lsid": PARENT}]}, ok()))
        cmd = {"commitTransaction": 1, **FIELDS, "commitTimestamp": TS}
        steps.extend((admin("prepared.commit", cmd, ok()),
                      admin("prepared.commit", {"commitTransaction": 1, **FIELDS}, ok())))
        publish = True
    return schedule(db, (*steps, read(db, publish), end()))


def invalid(label, prepared, value):
    db = ("prepared_" if prepared else "prepared_ordinary_") + label
    steps = list(begin(db))
    if prepared:
        steps.append(setup())
    fields = {} if value is None else {"commitTimestamp": value}
    expected = fail(14 if type(value) is int else 72)
    steps.append(admin("prepared.invalid", {"commitTransaction": 1, **FIELDS, **fields}, expected))
    # A missing timestamp leaves the prepared transaction available to abort.
    # The published helper also allows an already-aborted transaction after other errors.
    steps.append(abort(None if value is None else OneOf((ok(), fail(251)))))
    return schedule(db, (*steps, read(db, False), end()))


def committed():
    db = "prepared_finished_timestamp"
    command = {"commitTransaction": 1, **FIELDS, "commitTimestamp": TS}
    commit = admin("prepared.commit", command, ok())
    bad = admin("prepared.finished_type", {**command, "commitTimestamp": 5}, fail(14))
    retry = admin("prepared.commit", {"commitTransaction": 1, **FIELDS}, ok())
    visible = read(db, True)
    return schedule(db, (*begin(db), setup(), commit, visible, bad, visible, retry, visible, end()))


def histories():
    for action in ("commit", "abort", "repeat", "frozen", "kill", "all", "pattern"):
        yield case(action)
    yield invalid("missing", True, None)
    yield invalid("timestamp", False, Timestamp(3 << 32 | 3))
    yield committed()
    for prepared in False, True:
        yield invalid("number", prepared, 5)
        yield invalid("zero", prepared, Timestamp(0))
