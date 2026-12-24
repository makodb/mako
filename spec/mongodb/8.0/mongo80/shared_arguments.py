"""Internal arguments with scoped witnesses on private router and member connections."""

from dataclasses import replace

from . import hello_fields, owners, replica, request_metadata as shared, sample_markers
from .placement import cursor
from .routing import WIRE, admin
from .terms import Bind, Contains, History, IfPresent, Kind, Long, Number, Ref, SourceReview, Step, TimeFloor, fail, ok

SUITE = "shared-arguments"
CONFIG = "$configTime"
TOPOLOGY = "$topologyTime"
CLOCK = "$clusterTime"
AUDIT = "$audit"
ROLES = "$impersonatedRoles"
USER = "$impersonatedUser"
AUTO = "allowImplicitCollectionCreation"
CLIENT = {**hello_fields.BASE, "application": {"name": "contract-forwarded"}}
DOC = {"_id": 1}


def member_info():
    db = "route_shared_member_catalog"
    _, assign = owners.assignment(db, owners.SHARD)
    initial = shared.seed(db)
    intro = sample_markers.internal_client()
    result = ok(isWritablePrimary=True, configsvr=Number(2, True),
                isImplicitDefaultMajorityWC=IfPresent(True))
    probe = admin("shared.server_role", {"hello": 1}, result, member=True)

    def data(step):
        return owners.DataStep(step.rules, step.request, step.expect, review=step.review)

    role = ok(isWritablePrimary=True, setName=owners.SET, isImplicitDefaultMajorityWC=IfPresent(True))
    greeting = replace(intro, expect=replace(role, absent=(*role.absent, "configsvr")),
                       rules=(*intro.rules, "shared.server_role"))
    status = shared.status()
    position = Contains({"ts": TimeFloor(shared.COMMITTED), "t": shared.TERM})
    present = Contains({"lastCommittedOpTime": Contains({"ts": Kind.LOGICAL_TIME, "t": Kind.POSITIVE_INT64})})
    candidate = SourceReview("shared.position_present", present)
    build = ok(version=Kind.NONEMPTY, lastCommittedOpTime=IfPresent(position))
    info = replace(admin("shared.commit_position", {"buildInfo": 1}, build), review=candidate)
    catalog = {"listDatabases": 1, "nameOnly": True, "filter": {"name": db}}
    listed = ok(databases=[{"name": db}], lastCommittedOpTime=IfPresent(position))
    listed = replace(listed, absent=(*listed.absent, "totalSize", "totalSizeMb"))
    listing = replace(admin("shared.commit_position", catalog, listed), review=candidate)
    result = ok(version=Kind.NONEMPTY)
    routed = admin("shared.no_forward", {"buildInfo": 1},
                   replace(result, absent=(*result.absent, "lastCommittedOpTime", "readOnly",
                                           "additionalParticipants")))
    return History(db, (assign, initial, intro, probe, data(greeting), data(status), data(info), data(listing), routed),
                   replica.SHARDS)


def out_of_band():
    intro = sample_markers.internal_client()
    times = {CONFIG: "config", TOPOLOGY: "topology"}
    fields = {k: Bind(name, Kind.LOGICAL_TIME) for k, name in times.items()}
    fields[CLOCK] = Contains({"clusterTime": Bind("logical", Kind.LOGICAL_TIME)}, ("signature",))
    intro = replace(intro, rules=(*intro.rules, "shared.internal_time"),
                    expect=replace(intro.expect, fields={**intro.expect.fields, **fields}))
    sent = {k: Ref(name, Kind.LOGICAL_TIME) for k, name in times.items()}
    advanced = {k: TimeFloor(bound) for k, bound in sent.items()}
    sent[CLOCK] = {"clusterTime": Ref("logical", Kind.LOGICAL_TIME)}
    advanced[CLOCK] = Contains({"clusterTime": TimeFloor(sent[CLOCK]["clusterTime"])}, ("signature",))
    echo = admin("shared.internal_time", {"ping": 1, **sent}, ok(**advanced), member=True)
    external = ok(**{CLOCK: Contains({"clusterTime": Kind.LOGICAL_TIME,
                                     "signature": Contains({"keyId": Kind.INT64, "hash": Kind.BINARY})})})
    external = replace(external, absent=(*external.absent, CONFIG, TOPOLOGY, "$configServerState", "$gleStats"))
    public = admin("shared.external_time", {"ping": 1}, external)
    return History("shared_internal_times", (intro, echo, public), replica.ROUTER)


def creation(allowed):
    db = "shared_implicit_" + str(int(allowed))
    create = shared.wire(db, "shared.anchor", {"create": "anchor"}, ok())
    intro = sample_markers.internal_client()
    cmd = {"insert": shared.COLL, "documents": [DOC], AUTO: allowed, "writeConcern": {}, "$db": db}
    error = Contains({"index": 0, "code": 227, "errmsg": Kind.NONEMPTY})
    reject = Contains({"ok": Number(1), "n": 0, "writeErrors": [error]}, ("writeConcernError",))
    insert = Step((*WIRE, "shared.direct"), cmd, ok(n=1), on_member=True,
                  review=None if allowed else SourceReview("shared.creation", reject))
    find = shared.wire(db, "shared.effect", {"find": shared.COLL},
                       cursor([DOC], db + "." + shared.COLL))
    names = [{"name": shared.COLL, "type": "collection"}]
    listing = shared.wire(db, "shared.effect", {"listCollections": 1, "nameOnly": True,
                                              "filter": {"name": shared.COLL}},
                          cursor(names, db + ".$cmd.listCollections"))
    return History(db, (create, intro, insert, find, listing), replica.ROUTER)


def options():
    yield "client", {"$client": CLIENT}
    yield "audit_empty", {AUDIT: {ROLES: []}}
    # Match the metadata shape in out_merge_on_secondary_metadata.js.
    # Only a read on the isolated no-auth shard receives this value.
    yield "audit_user", {AUDIT: {USER: {"user": "testUser", "db": "test"},
                                ROLES: [{"role": "readWrite", "db": "test"}]}}
    yield "old_state", {"$configServerState": {}}
    yield "tracking", {"tracking_info": {}}
    yield "unprefixed", {"expectPrefix": False}
    yield "no_bypass", {"mayBypassWriteBlocking": False}
    yield "deadline", {"maxTimeMS": 10000, "maxTimeMSOpOnly": Long(5000)}
    yield "origin", {"maxTimeMS": 10000, "usesDefaultMaxTimeMS": True}
    yield "ordinary", {"help": False}
    yield "explicit", {AUTO: False}


def read(label, extra, code=None):
    db = "shared_option_" + label
    initial = shared.seed(db)
    query, expected = shared.reading(db)
    cmd = {**query, **extra, "readConcern": {}, "$db": db}
    step = Step((*WIRE, "shared.shape" if code else "shared.envelope"),
                cmd, fail(code) if code else expected, on_member=True)
    if label == "scalar":
        step = replace(step, rules=(*WIRE, "shared.scalar"), review=SourceReview("shared.strict_audit", fail(14)))
    elif label == "audit_user":
        step = replace(step, rules=(*WIRE, "shared.audit_user"))
    routed = shared.wire(db, "shared.effect", query, expected)
    return History(db, (initial, sample_markers.internal_client(), step, routed), replica.ROUTER)


def malformed():
    yield read("scalar", {AUDIT: 1})
    yield read("bad_user", {AUDIT: {USER: 1, ROLES: []}}, 2)
    for name, value in (("client", {"$client": 1}), ("roles", {AUDIT: {ROLES: 1}}),
                        ("clock", {CONFIG: 1}), ("topology", {TOPOLOGY: 1}),
                        ("default", {"usesDefaultMaxTimeMS": []}), ("help", {"help": {}})):
        yield read("bad_" + name, value, 14)


def comparisons():
    from .option_pairs import malformed as substitute

    # Use only observed configuration and topology times in the valid request.
    clocks = out_of_band()
    intro, echo, public = clocks.steps
    bad = [Step((*WIRE, "shared.shape"), substitute(echo.request, key, 1), fail(14), on_member=True)
           for key in (CONFIG, TOPOLOGY)]
    yield replace(clocks, name="shared_clock_controls", steps=(intro, *bad, echo, public))

    typed = dict(options())
    for label, key, wrong, code in (("client", "$client", 1, 14), ("audit_empty", AUDIT + "." + ROLES, 1, 14),
                                    ("audit_user", AUDIT + "." + USER, 1, 2), ("ordinary", "help", {}, 14),
                                    ("origin", "usesDefaultMaxTimeMS", [], 14)):
        plan = read("contrast_" + label, typed[label])
        initial, hello, control, plain = plan.steps
        bad = Step((*WIRE, "shared.shape"), substitute(control.request, key, wrong), fail(code), on_member=True)
        yield replace(plan, steps=(initial, hello, bad, control, plain))


def histories():
    from . import declared_shared as types
    yield member_info()
    yield out_of_band()
    for allowed in (False, True):
        yield creation(allowed)
    for name, opts in options():
        plan = read(name, opts)
        fields = [key for key in types.READS if key in opts]
        yield types.before(plan, types.METADATA, *fields) if fields else plan
    yield from malformed()
    yield from comparisons()
