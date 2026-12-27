"""Reject malformed start metadata and recovery tokens on the initiating router."""

from dataclasses import replace

from . import child_sessions as child
from .declared_catalog import rejected
from .operator_trials import WIRE, failure
from .terms import Contains, Long, Number, OneOf, fail, ok, require


SUITE = "declaration-transactions"
PREFIX = "child_typed_"
START = ("lsid", "lsid.id", "lsid.uid", "lsid.txnNumber", "lsid.txnUUID",
         "txnNumber", "autocommit", "startTransaction")
TOKEN = ("recoveryToken", "recoveryToken.recoveryShardId")
DECISION = "after_bad_token"
RETRY = "declaration.token_retry"
PROBE = "declaration.token_probe"
NEXT = "declaration.parent_next"


def retry(base, path, action, probe):
    start, create, insert, finish, read, end = base.steps
    empty = child.read(base.name, False)
    bad = rejected(finish, path, "declaration.token_type")
    steps = [start, create, insert, bad, empty]
    missing = failure(251)
    if probe:
        fields = {key: insert.request[key] for key in ("lsid", "txnNumber", "autocommit")}
        visible = child.read(base.name, True)
        outcome = OneOf((visible.expect, missing), agreement=DECISION)
        steps.append(replace(visible, rules=(*WIRE, PROBE), request={**visible.request, **fields}, expect=outcome))

    # A command error can make the transaction unavailable. Only a
    # surviving transaction can publish its document on commit.
    success = Contains({"ok": Number(1)}, ("code", "errmsg", "cursor", "writeErrors", "writeConcernError"))
    decision = DECISION if probe or action == "commit" else None
    retry_reply = OneOf((success, missing), agreement=decision)
    result = OneOf((read.expect, empty.expect), agreement=DECISION) if action == "commit" else empty.expect
    steps.append(replace(finish, rules=(*WIRE, RETRY), expect=retry_reply))
    steps.append(replace(read, rules=(*WIRE, RETRY), expect=result))

    # The same parent must remain usable with a strictly higher number.
    new = {"_id": 2}
    higher = Long(1)
    write = {**insert.request, "documents": [new], "txnNumber": higher}
    confirm = {"commitTransaction": 1, **{k: v for k, v in finish.request.items() if k != finish.command},
               "txnNumber": higher}
    select = {"find": child.COLL, "filter": new}
    expected = Contains({"ns": base.name + "." + child.COLL, "id": Long(0), "firstBatch": [new]})
    steps.extend((replace(insert, request=write, rules=(*WIRE, NEXT)),
                  replace(finish, request=confirm, rules=(*WIRE, NEXT)),
                  child.local(base.name, NEXT, select, ok(cursor=expected)), end))
    return replace(base, steps=tuple(steps))


def history(path, action, *, probe=False):
    # Use a live session, distinguishing a child's parent number from the
    # outer transaction number in the command.
    extra = {"lsid.txnUUID": child.CHILD, "lsid.txnNumber": child.BOTH}.get(path, {})
    label = "typed_" + path.replace(".", "_")
    require(path in TOKEN and action in ("commit", "abort")
            or path in START and action == "commit" and not probe, "transaction control")
    if probe:
        label += "_probe"
    base = child.transaction(label, extra, action)
    if path in TOKEN:
        return retry(base, path, action, probe)
    start, create, insert, finish, read, end = base.steps
    empty = child.read(base.name, False)
    bad = rejected(insert, path, "declaration.transaction_type")
    if path == "lsid.uid":
        bad.request["lsid"]["uid"] = "wrong"
    return replace(base, steps=(start, create, bad, empty, insert, finish, read, end))


def after_finish(path, action):
    """Check parsing after the first result and its state are already known."""
    require(path in TOKEN and action in ("commit", "abort"), "terminal token check")
    label = "typed_finished_" + path.replace(".", "_")
    base = child.transaction(label, {}, action)
    start, create, insert, finish, read, end = base.steps
    bad = rejected(finish, path, "declaration.finished_token")
    bad = replace(bad, expect=fail(14))
    again = replace(finish, rules=(*WIRE, "declaration.repeat_decision"),
                    expect=ok() if action == "commit" else fail(251))
    return replace(base, steps=(start, create, insert, finish, read, bad, read, again, read, end))


def histories():
    for path in START:
        yield history(path, "commit")
    for path in TOKEN:
        for action in ("commit", "abort"):
            yield history(path, action)
            yield history(path, action, probe=True)
            yield after_finish(path, action)
