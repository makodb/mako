"""Direct C error API selection and a separate peer for write errors."""

from dataclasses import dataclass

from . import client_lifetime, estimated
from .client import Call, ClientHistory, event
from .terms import Contains, Kind, fail, ok, require
from .writes import write_error


SUITE = "client-errors"
SET = "mongoc_client_set_error_api"
CONFIGURE = "client.error_api"
QUERY = "client.error_query"
CONTINUE = "client.error_continue"
LEGACY = "client.legacy_write_error"
CURRENT = "client.current_write_error"
APIS = (SET, "mongoc_collection_insert_one")
SCHEDULES = ((), (1,), (2,), (1, 2), (2, 1), (2, 2), (0,), (3, 2, 0))


def assignment(version, already_set, rule):
    require(type(version) is int and 0 <= version <= 3, "bounded error API argument")
    accepted = version in (1, 2) and not already_set
    result = Contains({"success": accepted, "loggedError": not accepted, "events": []}, ("error", "reply"))
    return Call((rule,), None, {"api": SET, "version": version}, result)


def schedule(versions):
    require(type(versions) is tuple and versions in SCHEDULES, "reviewed error API selections")
    suffix = "_".join(map(str, versions)) or "default"
    steps = []
    selected = None
    for version in versions:
        steps.append(assignment(version, selected is not None, CONFIGURE))
        if steps[-1].expect.fields["success"]:
            selected = version

    def command(rule, cmd, fields):
        request = {"api": client_lifetime.COMMAND, "database": "contract", "command": cmd}
        result = Contains({"events": [event(cmd)], **fields}, () if "error" in fields else ("error",))
        steps.append(Call((rule, "client.monitor"), next(iter(cmd)), request, result))

    issue = Contains({"domain": "server" if selected == 2 else "query", "code": 26, "message": Kind.NONEMPTY})
    command(QUERY, {"listIndexes": "c_missing_error_api_" + suffix, "cursor": {}},
            {"success": False, "error": issue, "reply": fail(26)})
    command(CONTINUE, {"ping": 1}, {"success": True, "reply": ok()})
    return ClientHistory("driver-error-api-" + suffix, tuple(steps))


def histories():
    return [schedule(versions) for versions in SCHEDULES]


@dataclass(frozen=True)
class Case:
    """One item error on an acknowledged write to a collection containing _id 1."""
    version: int
    release: bool = False

    def __post_init__(self):
        require(type(self.version) is int and self.version in (1, 2), "public error API version")
        require(type(self.release) is bool and (not self.release or self.version == 1), "legacy fallback")

    @property
    def name(self):
        return "peer_error_api_" + str(self.version) + ("_261" if self.release else "")

    @property
    def rules(self):
        return ("client.legacy_collection_261" if self.release else CURRENT if self.version == 2 else LEGACY,)

    def hello(self):
        return estimated.Case(False).hello()

    def compile(self):
        choice = assignment(self.version, False, self.rules[0])
        document = {"_id": 1}
        collection = "peer_error_api_" + str(self.version)
        request = {"api": APIS[1], "collection": collection, "document": document}
        started = event({"insert": collection, "documents": [document]}, ("lsid", "txnNumber"))
        domain = "collection" if self.release else "server" if self.version == 2 else "command"
        issue = Contains({"domain": domain,
                          "code": 11000, "message": Kind.NONEMPTY})
        summary = Contains({"insertedCount": 0, "writeErrors": [write_error(0, 11000)]},
                           ("insertedId", "writeConcernErrors"))
        result = Contains({"events": [started], "success": False, "reply": summary, "error": issue})
        step = Call(self.rules, "insert", request, result)
        reply = {"ok": 1.0, "n": 0, "writeErrors": [{"index": 0, "code": 11000, "errmsg": "duplicate key"}]}
        return ClientHistory(self.name, (choice, step)), (reply,)


CASES = (Case(1), Case(2), Case(1, release=True))


def selected(plan, *, allow_peer=False):
    if not (plan.name.startswith(("driver-error-api-", "peer_error_api_"))
            or any(step.request.get("api") == SET or
                   {CONFIGURE, QUERY, CONTINUE, LEGACY, CURRENT}.intersection(step.rules) for step in plan.steps)):
        return False
    if plan not in histories() and not (allow_peer and any(plan == c.compile()[0] for c in CASES)):
        raise ValueError("invalid error API program")
    return True
