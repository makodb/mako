"""Connection loss before a first transaction statement reaches the server."""

from dataclasses import replace

from .client import Call, Client
from .commit_programs import Commits, replace_event
from .stable_client import ordinary
from .terms import Contains, Kind, Labels, require
from .transaction_client import State


TRANSIENT = "TransientTransactionError"
NORETRY = "client.txn_statement_loss"
CLOSE = "client.txn_close"
DIRTY = "client.txn_dirty"
LABEL = "client.txn_label"
HAS_LABEL = "mongoc_error_has_label"
CASES = {"insert": ("retryable-writes", 1), "find": ("do-not-retry-read-in-transaction", 0)}


def interrupted(command):
    require(command in CASES, "one published transaction network error")
    c = Commits(0, True, prefix="connection_" + command)
    c.method("session_get_dirty", DIRTY, value=False)
    c.begin(w=None)
    c.inspect()
    args = {"closeRequest": command, "useSession": True}
    fields = {command: c.collection, **c._fields(), "startTransaction": True}
    result = {"closedRequest": command,
              "error": Contains({"streamSocket": True, "message": Kind.NONEMPTY})}
    if command == "insert":
        api = "insert_one"
        args["document"] = {"_id": 1}
        fields.update(documents=[args["document"]], ordered=True)
        labels = Labels((TRANSIENT,), ("RetryableWriteError", "UnknownTransactionCommitResult"))
        result["reply"] = Contains({"errorLabels": labels})
    else:
        api = "find_with_opts"
        fields["filter"] = args["filter"] = {}
        result.update(rows=[], errorReply=Contains({"errorLabels": Labels((TRANSIENT,))}))
    Client.call(c, api, args, ("client.txn_first", CLOSE, NORETRY), [fields],
                success=False, absent=("writeConcern", "readConcern"), **result)
    negatives = ("TransientTransaction", TRANSIENT.lower())
    if command == "insert":
        negatives += ("RetryableWriteError", "UnknownTransactionCommitResult")
    for label in (TRANSIENT, *negatives, TRANSIENT):
        request = {"api": HAS_LABEL, "label": label}
        expected = Contains({"value": label == TRANSIENT, "events": []}, ("error", "reply"))
        c.calls.append(Call((LABEL,), None, request, expected))
    # The first statement consumed the start flag even though delivery failed.
    c.empty = False
    c.state = State.IN_PROGRESS
    c.inspect()
    c.method("session_get_dirty", DIRTY, value=True)
    c.terminal(False)
    c.inspect()
    c.method("session_get_dirty", DIRTY, value=True)
    c.end()
    c.find({}, sort={"_id": 1})
    # Destruction discards the dirty server session, even after an abort.
    step = c.calls.pop()
    event, = step.expect.fields["events"]
    cmd = event["command"]
    session = replace(cmd.fields["lsid"]["id"], fresh=True)
    after = replace(cmd, fields={**cmd.fields, "lsid": {"id": session}})
    c.calls.append(replace_event(step, after, DIRTY))
    return replace(c.finish(), retry_writes=True, retry_reads=True)


def histories():
    return tuple(ordinary(interrupted(command) for command in CASES))
