"""Read and write defaults observed by tagged public commands on private deployments."""

from dataclasses import dataclass

from . import child_sessions, read_admission, replica, routing
from .placement import cursor
from .terms import Bind, ConcernLog, Contains, FreshPassword, History, Kind, Long, Number, Ref, Step, ok, require

SUITE = "applied-concerns"
# The seven published combinations. Reset clears only the read default.
SCENARIOS = {
    "plain": ("fresh", True, False), "provided": ("fresh", True, True),
    "inherit": ("target", False, False),
    "override": ("different", True, False), "labeled": ("different", True, True),
    "reset": ("reset", True, False), "again": ("reset", True, True),
}
TARGET_READ = {"level": "majority"}
TARGET_WRITE = {"w": "majority", "wtimeout": 1234567}
DIFFERENT_WRITE = {"w": 1, "wtimeout": 7654321}
READ = {"find", "count", "distinct", "aggregate"}
REPL_ONLY = {"renameCollection", "cloneCollectionAsCapped", "appendOplogNote"}


@dataclass(frozen=True)
class Application(Step):
    scenario: str = ""
    observer: str = ""


def requirements(cmd, scenario):
    """Return the explicit fields to send, and the effective values to verify separately."""
    _, supplied, provenance = SCENARIOS[scenario]
    given = {"provenance": "clientSupplied"} if provenance else {}
    source = "clientSupplied" if supplied else "customDefault"
    request, observed = {}, {}
    if cmd in READ:
        if supplied:
            request["readConcern"] = {**TARGET_READ, **given}
        observed["readConcern"] = Contains({**TARGET_READ, "provenance": source})
    if cmd not in READ or cmd == "aggregate":
        if supplied:
            request["writeConcern"] = {**TARGET_WRITE, **given}
        observed["writeConcern"] = Contains({"w": "majority", "wtimeout": Number(1234567, True),
                                             "provenance": source})
    return request, observed


def settings(state):
    def change(read, write):
        cmd = {"setDefaultRWConcern": 1, "defaultReadConcern": read, "writeConcern": {"w": "majority"}}
        if write:
            cmd["defaultWriteConcern"] = write
        return routing.admin("applied.configure", cmd, ok(defaultReadConcern=Contains(read or {"level": "local"})))

    if state == "target":
        yield change(TARGET_READ, TARGET_WRITE)
    if state in ("different", "reset"):
        yield change({"level": "local"}, DIFFERENT_WRITE)
    if state == "reset":
        yield change({}, None)
    read = TARGET_READ if state == "target" else {"level": "local"}
    write = {"fresh": {"w": "majority"}, "target": TARGET_WRITE}.get(state, DIFFERENT_WRITE)
    effective = {k: Number(v, True) if type(v) is int else v for k, v in write.items()}
    result = ok(defaultReadConcern=Contains(read), defaultWriteConcern=Contains(effective),
                defaultReadConcernSource="implicit" if state in ("fresh", "reset") else "global",
                defaultWriteConcernSource="implicit" if state == "fresh" else "global")
    yield routing.admin("applied.configure", {"getDefaultRWConcern": 1}, result)


def profile_read(db, tag, effective, member):
    filters = {"command.comment": tag, "errCode": {"$exists": False}}
    # An output pipeline can issue subordinate operations with the same
    # comment. The published filter selects the attributed operation.
    for family, fields in effective.items():
        for key, value in fields.fields.items():
            filters[family + "." + key] = value.value if type(value) is Number else value
    request = {"find": "system.profile", "filter": filters, "readConcern": {"level": "local"},
               "projection": {"_id": 0, "command.comment": 1, "readConcern": 1, "writeConcern": 1}, "$db": db}
    entry = Contains({"command": Contains({"comment": tag}), **effective})
    return Step((*routing.WIRE, "applied.profile"), request, cursor([entry], db + ".system.profile"),
                on_member=member)


def observation(profile, step, effective):
    tag = step.request["comment"]
    db = tag.removesuffix("_" + step.command)
    require(tag == db + "_" + step.command and db.startswith("applied_"), "scoped concern marker")
    if step.observer == "log":
        result = ok(log=ConcernLog(step.command, tag, effective))
        return routing.admin("applied.log", {"getLog": "global"}, result, member=profile == replica.ROUTER)
    require(step.observer == "profile", "published observer")
    return profile_read("route_" + db, tag, effective, profile == replica.ROUTER)


class Check:
    def __init__(self, profile, scenario, family):
        require(profile in ("replica", replica.ROUTER) and scenario in SCENARIOS, "published defaults scenario")
        require(family in ("profile", "log", "access", "final"), "known command family")
        self.profile, self.scenario = profile, scenario
        self.observer = "profile" if family == "profile" else "log"
        self.name = f"applied_{family}_{profile}_{scenario}"
        self.db = "route_" + self.name
        self.member = profile == replica.ROUTER
        self.steps = [routing.enable(self.db, routing.SHARD)] if self.member else []
        self.steps.extend(settings(SCENARIOS[scenario][0]))
        self.tags = set()

    def issue(self, body, expect, *, db=None, direct=False):
        self.steps.append(Step((*routing.WIRE, "applied.setup"), {**body, "$db": db or self.db}, expect,
                               on_member=direct and self.member))

    def measure(self, body, expect, *, db=None):
        cmd = next(iter(body))
        require(not self.member or cmd not in REPL_ONLY, "private replica command")
        tag = self.name + "_" + cmd
        require(tag not in self.tags and not {"readConcern", "writeConcern", "comment", "$db"} & body.keys(),
                "one tagged command with no preexisting concerns")
        self.tags.add(tag)
        given, effective = requirements(cmd, self.scenario)
        extra = {"comment": tag, **given} if self.member else {**given, "comment": tag}
        request = {**body, **extra, "$db": db or self.db}
        self.steps.append(Application((*routing.WIRE, "applied.request"), request, expect,
                                      scenario=self.scenario, observer=self.observer))
        self.steps.append(observation(self.profile, self.steps[-1], effective))

    def finish(self):
        return History(self.name, tuple(self.steps), self.profile)


def profiled(profile, scenario):
    p = Check(profile, scenario, "profile")
    c = "items"
    ns = p.db + "." + c
    row = {"_id": 1, "x": 1}
    one = Number(1, True)
    stamp = Ref("seedTime", Kind.LOGICAL_TIME)
    p.issue({"insert": c, "documents": [row], "writeConcern": {"w": "majority"}},
            ok(n=one, operationTime=Bind(stamp.name, stamp.kind)))
    p.issue({"find": c, "readConcern": {"level": "majority", "afterClusterTime": stamp}}, cursor([row], ns))
    p.issue({"profile": 2}, ok(was=Number(0, True)), direct=True)
    p.measure({"find": c, "filter": {"x": 1}}, cursor([row], ns))
    p.measure({"count": c, "query": {"x": 1}}, ok(n=one))
    p.measure({"distinct": c, "key": "x"}, ok(values=[1]))
    aggregate = {"aggregate": c, "pipeline": [{"$match": {"x": 1}}, {"$out": "exported"}], "cursor": {}}
    p.measure(aggregate, ok(cursor=Contains({"id": Long(0), "firstBatch": []})))
    p.issue({"find": "exported"}, cursor([row], p.db + ".exported"))
    p.measure({"insert": c, "documents": [{"_id": 2, "x": 2}]}, ok(n=one))
    p.measure({"findAndModify": c, "query": {"x": 1}, "update": {"$set": {"x": 3}}},
              ok(value=row, lastErrorObject=Contains({"n": one, "updatedExisting": True})))
    p.measure({"createIndexes": c, "indexes": [{"key": {"x": 1}, "name": "x_1"}]}, ok())
    p.measure({"dropIndexes": c, "index": "x_1"}, ok())
    p.measure({"collMod": c, "validator": {}}, ok())
    if not p.member:
        p.measure({"cloneCollectionAsCapped": c, "toCollection": "copy", "size": 10485760}, ok())
        p.measure({"renameCollection": ns, "to": p.db + ".moved"}, ok(), db="admin")
        c = "moved"
    p.measure({"convertToCapped": c, "size": 10485760}, ok())
    p.measure({"drop": c}, ok())
    p.issue({"profile": 0}, ok(was=Number(2, True)), direct=True)
    return p.finish()


def log_level(p, enabled):
    step = routing.admin("settings.write", {"setParameter": 1, "logLevel": int(enabled)}, ok(), member=p.member)
    p.steps.append(step)


def logged_writes(profile, scenario):
    p = Check(profile, scenario, "log")
    c, ns = "items", p.db + ".items"
    one = Number(1, True)
    doc = {"_id": 2, "x": 2}
    p.issue({"insert": c, "documents": [{"_id": 1, "x": 1}], "writeConcern": {"w": 1}}, ok(n=one))
    log_level(p, True)
    p.measure({"update": c, "updates": [{"q": {"x": 1}, "u": {"$set": {"x": 3}}}]},
              ok(n=one, nModified=one))
    p.measure({"delete": c, "deletes": [{"q": {"x": 3}, "limit": 1}]}, ok(n=one))
    result = Contains({"ok": Number(1), "idx": Number(0, True), "n": one})
    batch = Contains({"id": Long(0), "firstBatch": [result], "ns": "admin.$cmd.bulkWrite"})
    p.measure({"bulkWrite": 1, "ops": [{"insert": 0, "document": doc}], "nsInfo": [{"ns": ns}]},
              ok(nInserted=one, nErrors=Number(0, True), cursor=batch), db="admin")
    p.issue({"find": c}, cursor([doc], ns))
    p.steps.append(child_sessions.start())
    for number, commit in ((1, False), (2, True)):
        row = {"_id": number + 2}
        txn = read_admission.tx(number)
        p.issue({"insert": c, "documents": [row], **txn, "startTransaction": True}, ok(n=one))
        name = "commitTransaction" if commit else "abortTransaction"
        p.measure({name: 1, **txn}, ok(), db="admin")
        p.issue({"find": c, "filter": row}, cursor([row] if commit else [], ns))
    p.steps.append(child_sessions.end())
    if not p.member:
        p.measure({"appendOplogNote": 1, "data": {"task": p.name}}, ok(), db="admin")
    log_level(p, False)
    return p.finish()


def accounts(profile, scenario):
    p = Check(profile, scenario, "access")
    log_level(p, True)
    inherited = {"role": "reader", "db": p.db}
    privilege = {"resource": {"db": p.db, "collection": "items"}, "actions": ["find"]}
    p.issue({"createRole": "reader", "privileges": [], "roles": [], "writeConcern": {"w": 1}}, ok())
    p.measure({"createRole": "editor", "privileges": [], "roles": []}, ok())
    p.measure({"grantPrivilegesToRole": "editor", "privileges": [privilege]}, ok())
    p.measure({"revokePrivilegesFromRole": "editor", "privileges": [privilege]}, ok())
    p.measure({"grantRolesToRole": "editor", "roles": [inherited]}, ok())
    p.measure({"revokeRolesFromRole": "editor", "roles": [inherited]}, ok())
    p.measure({"updateRole": "editor", "privileges": [privilege]}, ok())
    p.measure({"createUser": "subject", "pwd": FreshPassword(), "roles": []}, ok())
    p.measure({"grantRolesToUser": "subject", "roles": [inherited]}, ok())
    p.measure({"revokeRolesFromUser": "subject", "roles": [inherited]}, ok())
    p.measure({"updateUser": "subject", "pwd": FreshPassword()}, ok())
    p.measure({"dropUser": "subject"}, ok())
    p.issue({"createUser": "local", "pwd": FreshPassword(), "roles": [], "writeConcern": {"w": 1}}, ok())
    p.measure({"dropAllUsersFromDatabase": 1}, ok(n=Number(1, True)))
    p.measure({"dropRole": "editor"}, ok())
    p.measure({"dropAllRolesFromDatabase": 1}, ok(n=Number(1, True)))
    log_level(p, False)
    return p.finish()


def last(profile, scenario):
    # The setting change itself has a provenance check. Isolate it to
    # avoid setting defaults for any scenario scheduled after it.
    p = Check(profile, scenario, "final")
    state = SCENARIOS[scenario][0]
    level = TARGET_READ if state == "target" else {"level": "local"}
    write = {"fresh": {"w": "majority"}, "target": TARGET_WRITE}.get(state, DIFFERENT_WRITE)
    log_level(p, True)
    p.measure({"setDefaultRWConcern": 1, "defaultReadConcern": level, "defaultWriteConcern": write},
              ok(defaultReadConcern=Contains(level)), db="admin")
    log_level(p, False)
    return p.finish()


def histories():
    for profile in ("replica", replica.ROUTER):
        for scenario in SCENARIOS:
            yield profiled(profile, scenario)
            yield logged_writes(profile, scenario)
            yield accounts(profile, scenario)
            yield last(profile, scenario)
