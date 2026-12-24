"""Reject malformed start metadata and recovery tokens on the initiating router."""

from dataclasses import replace

from . import child_sessions as child
from .declared_catalog import rejected


SUITE = "declaration-transactions"
PREFIX = "child_typed_"
START = ("lsid", "lsid.id", "lsid.uid", "lsid.txnNumber", "lsid.txnUUID",
         "txnNumber", "autocommit", "startTransaction")
TOKEN = ("recoveryToken", "recoveryToken.recoveryShardId")


def history(path, action):
    # Use a live session, distinguishing a child's parent number from the
    # outer transaction number in the command.
    extra = {"lsid.txnUUID": child.CHILD, "lsid.txnNumber": child.BOTH}.get(path, {})
    label = "typed_" + path.replace(".", "_")
    base = child.transaction(label, extra, action)
    start, create, insert, finish, read, end = base.steps
    empty = child.read(base.name, False)
    if path in START:
        bad = rejected(insert, path, "declaration.transaction_type")
        if path == "lsid.uid":
            bad.request["lsid"]["uid"] = "wrong"
        steps = start, create, bad, empty, insert, finish, read, end
    else:
        bad = rejected(finish, path, "declaration.token_type")
        steps = start, create, insert, bad, empty, finish, read, end
    return replace(base, steps=steps)


def histories():
    for path in START:
        yield history(path, "commit")
    for path in TOKEN:
        for action in ("commit", "abort"):
            yield history(path, action)
