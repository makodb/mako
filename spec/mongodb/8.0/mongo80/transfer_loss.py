"""One application commit, one automatic retry and one explicit retry."""

from dataclasses import replace

from . import owners, pin_faults, routed_txn, routing, shard_transactions as tx, stable_client
from .client import Call
from .terms import Bind, Contains, DifferentFrom, Kind, Labels, Long, Ref, ok, require


SUITE = "transfer-loss"
SOCKET = "client.transfer_socket"
UNKNOWN = "client.transfer_uncertain"
RELEASE = "client.transfer_release"
WINDOW = "client.transfer_window"
SCRIPTS = tuple((a, b) for a in ("close", "lose") for b in ("send", "close", "lose"))


def attempts(first, repeated, actions):
    require(actions in SCRIPTS and first.command == repeated.command == "commitTransaction",
            "two fixed commit attempts")
    exhausted = actions[-1] != "send"
    started, ended = first.expect.fields["routerEvents"]
    failed = Contains({**ended.fields, "phase": "failed", "failure": Kind.DOCUMENT, "streamSocket": True})
    again = Ref("transferRetry")
    retry = {**started, "requestId": Bind(again.name, DifferentFrom(ended.fields["requestId"]))}
    final = failed if exhausted else ended
    terminal = replace(final, fields={**final.fields, "requestId": again})
    request = {**first.request, "transferFaults": list(actions), "observeAttemptErrors": True,
               "inspectCommitLabels": True}
    fields = {"events": [*first.expect.fields["events"], *repeated.expect.fields["events"]],
              "routerEvents": [started, failed, retry, terminal],
              "transferApplied": list(actions), "hiddenCommits": [ok() for a in actions if a == "lose"],
              "commitLabels": {pin_faults.TRANSIENT: False, pin_faults.UNKNOWN: exhausted},
              "success": not exhausted}
    rules = ("client.monitor", routed_txn.RELEASE, SOCKET)
    if exhausted:
        rules += (UNKNOWN,)
        fields["error"] = Contains({"streamSocket": True, "message": Kind.NONEMPTY, "invalidState": False})
        labels = Labels((pin_faults.UNKNOWN, "RetryableWriteError"), (pin_faults.TRANSIENT,))
        fields["reply"] = Contains({"errorLabels": labels})
    else:
        fields["reply"] = ok()
    return replace(first, request=request, rules=rules,
                   expect=Contains(fields, () if exhausted else ("error",)))


def dirty(value):
    expect = Contains({"success": True, "events": [], "value": value}, ("error",))
    return Call((RELEASE,), None, {"api": "mongoc_client_session_get_dirty"}, expect)


def program(first, actions, *, suffix="", causal=False):
    require(actions in SCRIPTS, "known transfer interruption")
    base = tx.transfer_calls(first, True, suffix="_" + "_".join(actions) + suffix, causal=causal)
    steps = list(base.steps)
    i, j = [n for n, step in enumerate(steps) if step.command == "commitTransaction"]
    steps[i] = attempts(steps[i], steps[j], actions)
    require(steps[j - 1].request["api"] == "mongoc_client_session_get_server_id", "pin observation")
    exhausted = actions[-1] != "send"
    if exhausted:
        state = steps[j - 1]
        fields = {**state.expect.fields, "value": Long(0)}
        steps[j - 1] = replace(state, rules=(RELEASE,), expect=Contains(fields, state.expect.absent))
    # Observe both rows without attaching the explicit session. Only if
    # both requests stopped at the relay is the transfer still private.
    outside = []
    for read in steps[-2:]:
        require(read.command == "find" and "useSession" not in read.request, "outside application read")
        expect = read.expect
        if actions == ("close", "close"):
            expect = replace(expect, fields={**expect.fields, "rows": [{"_id": 1, "balance": 10}]})
        outside.append(replace(read, rules=(*read.rules, WINDOW), expect=expect))
    steps[j:j] = [dirty(True), *outside]
    steps.insert(i, dirty(False))
    return tx.commit_tokens(replace(base, steps=tuple(steps), retry_writes=exhausted))


def histories():
    return list(stable_client.ordinary(program(first, actions) for first in (routing.SHARD, owners.SHARD)
                                       for actions in SCRIPTS))
