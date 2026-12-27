"""Correlate private peer interruptions with the active synchronous C call."""

from dataclasses import dataclass
from functools import cache

from contract_export import canonical
import driver
import driver_tail
from mongo80 import client_batches, client_exhaust, client_metadata, grid_rejection, grid_removal
from mongo80.terms import Violation, check, same_pattern


# Only these single-threaded programs have a final blocking request
# followed exclusively by the listed local calls. No network retry or
# additional frame is manufactured after a rejected peer request.
FAMILIES = {
    "insert_many": (client_batches, "collection_insert_many", ()),
    "exhaust": (client_exhaust, "collection_find_with_opts", ()),
    "metadata": (client_metadata, "database_command_simple", ("client_set_apm_callbacks",)),
    "grid-removal": (grid_removal, "gridfs_remove_by_filename", ("gridfs_destroy",)),
    "grid-reject": (grid_rejection, "gridfs_bucket_upload_from_stream_with_id",
                    ("stream_file_get_fd", "stream_close", "stream_file_get_fd", "stream_destroy",
                     "gridfs_bucket_destroy")),
}
MALFORMED = object()


class RejectedConnection(Violation):
    """Before reading a greeting, the private server refused a new connection."""

    def __init__(self, step):
        super().__init__("unexpected reconnect")
        self.step = step


def same_interruption(peer):
    # A second failure is attributable only when it is a refusal
    # before any new request, inside the same open call.
    return (type(peer.interrupted) is int and bool(peer.errors)
            and all(type(e) is RejectedConnection and type(e.step) is int and e.step == peer.interrupted
                    for e in peer.errors[1:]))


@dataclass(frozen=True)
class Boundary:
    suite: str
    step: int
    prior: int
    total: int

    def includes(self, phase, prior):
        return (type(prior) is int and (
            phase == "handshake" and self.prior == prior == 0
            or phase == "request" and self.prior <= prior < self.total
            or phase == "extra" and prior == self.total))

    def describe(self, plan, result, refused):
        if result not in ("matched", "different", "invalidBSON"):
            raise ValueError("invalid interrupted call result")
        if type(refused) is not int or refused < 0:
            raise ValueError("invalid private connection refusal count")
        return {"call": driver_tail.position(self.step, plan.steps[self.step - 1]),
                "matchedBefore": self.step - 1, "matchedCleanup": len(plan.steps) - self.step,
                "result": result, "refusedConnections": refused}


@cache
def programs(suite):
    if suite not in FAMILIES:
        return {}
    model, active, cleanup = FAMILIES[suite]
    result = {}
    for case in model.CASES:
        if case is grid_removal.DIAGNOSTIC:
            continue  # separate private inspection of noncanonical output
        plan, script = case.compile()
        n = len(plan.steps) - len(cleanup)
        tail = tuple(s.request["api"] for s in plan.steps[n:])
        if n < 1 or tail != tuple("mongoc_" + api for api in cleanup):
            continue
        step = plan.steps[n - 1]
        if (step.request["api"] != "mongoc_" + active or not step.expect.fields["events"]
                or any(s.command is not None or s.expect.fields["events"] for s in plan.steps[n:])):
            continue
        # The pings in metadata programs without this shape are separated
        # by additional local settings and are excluded from this probe.
        if suite == "metadata" and any(s.expect.fields["events"] for s in plan.steps[:n - 1]):
            continue
        prior = sum(len(s.expect.fields["events"]) for s in plan.steps[:n - 1])
        result[plan.name] = (plan, script, Boundary(suite, n, prior, prior + len(step.expect.fields["events"])))
    return result


def boundary(suite, plan, script=None):
    saved = programs(suite).get(plan.name)
    if saved and same_pattern(saved[0], plan) and (script is None or same_pattern(saved[1], script)):
        return saved[2]
    return None


def selected(case, plan, script):
    for suite, (model, _, _) in FAMILIES.items():
        if type(case) is model.Case and case in model.CASES and case.name == plan.name and script is not None:
            return boundary(suite, plan, script)
    return None


def invoke(binary, peer, plan, scope):
    """Submit the original inputs one by one. The peer records the open call on error."""
    batch = list(driver.inputs(plan))
    uri = driver.connection_string(peer.server_address[1], plan, None)
    observations = []
    with driver._live_calls(binary, uri, plan, batch.__getitem__) as advance:
        for index in range(1, len(batch) + 1):
            peer.active = index
            try:
                value = advance()
            except driver.MalformedReply as error:
                # Only a fully framed response leaves the next boundary
                # intact. Never resynchronize on a truncated stream.
                if (not error.complete or error.index != index or index != scope.step or peer.interrupted != index
                        or not same_interruption(peer)):
                    raise
                value = MALFORMED
            finally:
                peer.active = None
            observations.append(value)
    return observations


def diagnose(plan, scope, site, index, observations, *, refused=0):
    if (scope is None or index != scope.step or type(index) is not int or len(observations) != len(plan.steps)
            or not scope.includes(site["phase"], site["prior"])):
        return None
    # The interrupted result is diagnostic only. Do not export a binding
    # from it. The setup and local teardown must pass on their own.
    bindings = {}
    result = "matched"
    for n, (s, value) in enumerate(zip(plan.steps, observations, strict=True), 1):
        if n == index and value is MALFORMED:
            result = "invalidBSON"
            continue
        try:
            check(s.expect, value, dict(bindings) if n == index else bindings)
        except Violation:
            if n != index:
                return None
            result = "different"
    return scope.describe(plan, result, refused)


def valid(suite, plan, site, item):
    scope = boundary(suite, plan)
    if scope is None or not scope.includes(site["phase"], site["prior"]) or type(item) is not dict:
        raise ValueError("invalid private peer call attribution")
    # Reports sort JSON member names. Only the plan above has BSON field order.
    expected = scope.describe(plan, item.get("result"), item.get("refusedConnections"))
    if canonical(item) != canonical(expected):
        raise ValueError("invalid private peer call attribution")
