"""Sourced audit contracts requiring a private, authorized Enterprise deployment."""

from dataclasses import replace

from . import admission, concern_options, routing
from .prerequisite import Observation, Program
from .terms import Contains, IfPresent, Kind, Number, Step, fail, ok

NAMES = ("getAuditConfig", "setAuditConfig", "logApplicationMessage")
EDITION = "MongoDB Enterprise 8.0 with permission to test auditing"
DESTINATION = {"destination": "file", "format": "JSON", "schema": "mongo"}
DATA = {"atype": "authCheck", "param.command": {"$in": ["find", "insert", "delete", "update", "findandmodify"]}}
MESSAGES = {"atype": "applicationMessage"}
DDL = {"atype": {"$in": ["createCollection", "dropCollection"]}}
NS = "specaudit.inventory"
VISIBLE = "application event one"
HIDDEN = "application event two"


def start(runtime, *, authorizing=False):
    cfg = {"auditLog": {**DESTINATION, "runtimeConfiguration": runtime}}
    if not runtime:
        cfg["auditLog"]["filter"] = DATA
        cfg["setParameter"] = {"auditAuthorizationSuccess": True}
    requested = {"topology": "replica", "member": "primary", "authorization": authorizing, "config": cfg}
    # A private directory is required. No fixed paths or credentials form part of the trace.
    return Observation(("edition.start",), "audit-startup", requested,
                       {"edition": "enterprise", "started": True, "newLog": True})


def registered():
    return routing.admin("edition.registered", {"listCommands": 1},
                         ok(commands=Contains({cmd: Contains({"apiVersions": []}) for cmd in NAMES})))


def read(filter_doc, success):
    return routing.admin("edition.current", {"getAuditConfig": 1},
                         ok(filter=filter_doc, auditAuthorizationSuccess=success,
                            generation=IfPresent(Kind.OBJECT_ID)))


def set_filter(filter_doc, success):
    return routing.admin("edition.change", {"setAuditConfig": 1, "filter": filter_doc,
                                           "auditAuthorizationSuccess": success}, ok())


def message(body, *, allowed=True):
    return routing.admin("edition.post" if allowed else "edition.role",
                         {"logApplicationMessage": body}, ok() if allowed else fail(13))


def denied(control):
    strict = admission.strict(control.request)
    concern = concern_options.unsupported(control.request, {"w": 1}, "edition.write_concern")
    return replace(strict, rules=(*admission.WIRE, "edition.strict")), concern


def event(action, **param):
    return Contains({"atype": action, "param": Contains(param), "result": Number(0, True)})


def window(*events):
    # Include both markers so an excluded message cannot escape the predicate.
    selector = {"connection": "measured", "since": "open", "through": "last-marker",
                "projection": {"applicationMessage": {"msg": [VISIBLE, HIDDEN]},
                               "createCollection": {"ns": [NS]}, "dropCollection": {"ns": [NS]}}}
    return Observation(("edition.events",), "audit-file", selector, list(events))


def runtime():
    current = read(MESSAGES, False)
    change = set_filter(DDL, False)
    steps = [start(True), registered(), set_filter(MESSAGES, False), current]
    for positive in (current, change, message(VISIBLE)):
        for invalid in denied(positive):
            steps.extend((invalid, current))
    steps.extend((message(VISIBLE), change, read(DDL, False),
                  Step((*routing.WIRE, "edition.ddl"), {"create": "inventory", "$db": "specaudit"}, ok()),
                  message(HIDDEN),
                  Step((*routing.WIRE, "edition.ddl"), {"drop": "inventory", "$db": "specaudit"}, ok()),
                  window(event("applicationMessage", msg=VISIBLE), event("createCollection", ns=NS),
                         event("dropCollection", ns=NS)),
                  Observation(("edition.persist",), "restart", {"preserve": "dbpath", "config": "same"},
                              {"cleanExit": True, "writablePrimary": True}),
                  read(DDL, False)))
    return Program("enterprise_runtime", EDITION, tuple(steps))


def static():
    return Program("enterprise_static", EDITION, (start(False), registered(), read(DATA, True)))


def access():
    def login(role):
        return Observation(("edition.identity",), "principal", {"db": "admin", "onlyRole": role},
                           {"authenticated": True, "roles": [{"role": role, "db": "admin"}]})
    return Program("enterprise_role", EDITION,
                   (start(True, authorizing=True), login("root"), registered(), set_filter(MESSAGES, False),
                    read(MESSAGES, False), login("userAdminAnyDatabase"), message(HIDDEN, allowed=False),
                    login("clusterAdmin"), message(VISIBLE), window(event("applicationMessage", msg=VISIBLE))))


def conflicts():
    for name, config in (("static_filter", {"auditLog": {**DESTINATION, "runtimeConfiguration": True, "filter": DDL}}),
                         ("static_success", {"auditLog": {**DESTINATION, "runtimeConfiguration": True},
                                             "setParameter": {"auditAuthorizationSuccess": False}})):
        request = {**start(True).request, "config": config}
        yield Program("enterprise_conflict_" + name, EDITION, (
            start(True), Observation(("edition.conflict",), "new-audit-startup", request,
                                     {"started": False, "loggedConfigurationError": True})))


def programs():
    return (runtime(), static(), access(), *conflicts())
