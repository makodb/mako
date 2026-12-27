"""One interrupted command on the server selected for a sharded transaction."""

from dataclasses import replace

from .terms import Contains, Kind, Labels, require


TRANSIENT = "TransientTransactionError"
UNKNOWN = "UnknownTransactionCommitResult"
TARGET = "client.router_target"
ABORT = "client.router_abort_error"
COMMIT = "client.router_commit_error"
CODES = {24: "LockTimeout", 91: "ShutdownInProgress", 11601: "Interrupted"}


def action(fault, command):
    """Fixed reply profiles. An 8.0 driver must not infer labels from a code."""
    require(fault.get("failCommands") == [command], "target the next command only")
    terminal = command in ("commitTransaction", "abortTransaction")
    if not terminal and fault == {"failCommands": [command], "closeConnection": True}:
        return "close"
    code = fault.get("errorCode")
    require(set(fault) == {"failCommands", "errorCode"} and type(code) is int
            and code in ((24, 91) if terminal else (91, 11601))
            and (command != "commitTransaction" or code == 24), "supported targeted error")
    error = {"ok": 0, "code": code, "codeName": CODES[code], "errmsg": "private transaction fault"}
    if code == 24 or (not terminal and code == 91):
        error["errorLabels"] = [TRANSIENT]
    return {"error": error}


def terminal(step, fault):
    """No retryable-write label. There is no second terminal attempt."""
    command = step.command
    require(command in ("commitTransaction", "abortTransaction"), "completion only")
    inject = action(fault, command)
    error = inject["error"]
    started, ended = step.expect.fields["routerEvents"]
    failed = Contains({**ended.fields, "phase": "failed", "failure": Contains(error)})
    fields = {"routerEvents": [started, failed], "events": step.expect.fields["events"],
              "routerApplied": [inject]}
    request = {**step.request, "routerFault": inject}
    rules = tuple(x for x in step.rules if x not in ("client.txn_commit", "client.txn_abort")) + (TARGET,)
    if command == "abortTransaction":
        return replace(step, request=request, rules=(*rules, ABORT),
                       expect=Contains({"success": True, **fields}, ("error",)))
    fields.update(success=False, reply=Contains({**error, "errorLabels": Labels((TRANSIENT,), (UNKNOWN,))}),
                  commitLabels={TRANSIENT: True, UNKNOWN: False},
                  error=Contains({"invalidState": False, "message": Kind.NONEMPTY}))
    return replace(step, request={**request, "inspectCommitLabels": True}, rules=(*rules, COMMIT),
                   expect=Contains(fields))
