"""Discovery of a visible follower, hidden delayed follower and arbiter."""

from dataclasses import dataclass, replace

from . import admission, concern_options, replica, voters
from .terms import ConfigReplyVersion, ConfigVersion, MessageWording, fail
from .terms import (Bag, Bind, Contains, History, IfPresent, Kind, Number, Ref, TimeFloor, ok, require)


SUITE = "member-discovery"
NAME = "discovery_member_roles"
ROLES = ("primary", "passive", "hidden", "arbiter")
HOSTS = tuple(Ref("discoveryHost" + str(i), Kind.STRING) for i in range(len(ROLES)))
VERSION = Ref("discoveryVersion", Kind.POSITIVE)
AFTER = Ref("discoveryWrite", Kind.LOGICAL_TIME)
OPTIONS = ({}, {"priority": 0}, {"priority": 0, "hidden": True, "secondaryDelaySecs": 3,
                                  "buildIndexes": False}, {"arbiterOnly": True})
COMMANDS = ("hello", "isMaster", "ismaster")


def bindings(addresses):
    require(len(addresses) == len(set(addresses)) == len(HOSTS)
            and all(type(s) is str and s for s in addresses), "four distinct members")
    return {key.name: address for key, address in zip(HOSTS, addresses)}


@dataclass(frozen=True)
class Greeting(voters.MemberStep):
    @property
    def command(self):
        # Both OP_MSG aliases use the hello declaration. Keep the actual
        # spelling in the frozen request and send it unchanged.
        return "hello"


def role(index, spelling, *, initial=False):
    require(spelling in COMMANDS, "member greeting")
    primary, passive, _, arbiter = HOSTS
    leader, follower, delayed, voting_only = index == 0, index in (1, 2), index == 2, index == 3
    legacy = spelling != "hello"
    role_key = "ismaster" if legacy else "isWritablePrimary"
    delay_key = "slaveDelay" if legacy else "secondaryDelaySecs"
    fields = {role_key: leader, "secondary": follower, "me": HOSTS[index],
              "primary": primary, "hosts": [primary], "passives": [passive], "arbiters": [arbiter],
              "setVersion": Bind(VERSION.name, VERSION.kind) if initial else VERSION,
              "setName": replica.SET_NAME, "maxBsonObjectSize": Number(16777216, True),
              "localTime": Kind.WALL_TIME, "readOnly": IfPresent(False)}
    if follower:
        fields["passive"] = True
    if voting_only:
        fields["arbiterOnly"] = True
    if delayed:
        fields.update({"hidden": True, "buildIndexes": False, delay_key: Number(3, True)})
    names = ("ismaster", "isWritablePrimary", "passive", "arbiterOnly", "hidden", "tags",
             "buildIndexes", "slaveDelay", "secondaryDelaySecs", "isImplicitDefaultMajorityWC", "cwwc")
    rules = [*voters.WIRE, "members.greeting"]
    if not initial and not voting_only:
        position = Contains({"ts": TimeFloor(AFTER), "t": Kind.INT64})
        fields["lastWrite"] = Contains({"opTime": position, "lastWriteDate": Kind.WALL_TIME,
                                        "majorityOpTime": position, "majorityWriteDate": Kind.WALL_TIME})
        rules.append("members.latest")
    base = ok(**fields)
    result = replace(base, absent=(*base.absent, *(key for key in names if key not in fields)))
    return Greeting(tuple(rules), {spelling: 1, "$db": "admin"}, result, via=ROLES[index])


def negotiate(rows):
    """One passive connection changes its vocabulary. A fresh one has no such state."""
    role_step = role(1, "isMaster")
    result = role_step.expect
    plain = replace(role_step, rules=(*role_step.rules, "members.negotiate"),
                    expect=replace(result, absent=(*result.absent, "helloOk")))
    capable = replace(plain, request={"isMaster": 1, "helloOk": True, "$db": "admin"},
                      expect=replace(result, fields={**result.fields, "helloOk": True}))

    def errors(modern, *, fresh=False):
        text = MessageWording("not primary", "not master") if modern else MessageWording("not master", "not primary")
        insert = {"insert": voters.COLL, "documents": [{"_id": 2}]}
        query = {"find": voters.COLL}
        for cmd, code, label in ((insert, 10107, "NotWritablePrimary"), (query, 13435, "NotPrimaryNoSecondaryOk")):
            reply = fail(code)
            reply = replace(reply, fields={**reply.fields, "codeName": label, "errmsg": text})
            yield voters.MemberStep((*voters.WIRE, "members.wording"), {**cmd, "$db": voters.DB},
                                    reply, via="passive", fresh_client=fresh)

    yield from errors(False)
    yield plain
    yield capable
    yield from errors(True)
    yield from errors(False, fresh=True)
    yield from errors(True)
    for member in ("primary", "passive"):
        read = voters.read(member, rows)
        yield replace(read, rules=(*voters.WIRE, "members.unchanged"))


def uninitialized():
    reply = ok(isWritablePrimary=False, secondary=False, isreplicaset=True, info=Kind.NONEMPTY,
               clientSupportsHello=IfPresent(Kind.BOOLEAN))
    return Greeting((*voters.WIRE, "members.unconfigured"), {"hello": 1, "helloOk": True, "$db": "admin"},
                    replace(reply, absent=(*reply.absent, "hosts", "setName", "primary")), via="initiator")


def history():
    members = [{"_id": i, "host": host, **OPTIONS[i]} for i, host in enumerate(HOSTS)]
    config = {"_id": replica.SET_NAME, "members": members}
    first = voters.MemberStep((*voters.WIRE, "members.setup"), {"replSetInitiate": config, "$db": "admin"},
                              ok(), via="initiator")

    def option(key, value):
        if key in ("priority", "secondaryDelaySecs"):
            return Number(value)
        return value

    expected = Bag([Contains({key: option(key, val) for key, val in m.items()}) for m in members])
    view = ok(config=Contains({"_id": replica.SET_NAME, "version": ConfigReplyVersion(ConfigVersion(VERSION)),
                               "members": expected}))
    read = voters.MemberStep((*voters.WIRE, "members.setup"), {"replSetGetConfig": 1, "$db": "admin"}, view)
    bad = concern_options.unsupported(first.request, {"w": 1}, "wc.unsupported")
    rejected = voters.MemberStep(bad.rules, bad.request, bad.expect, via=first.via)
    api = admission.strict(first.request)
    strict = voters.MemberStep(api.rules, api.request, api.expect, via=first.via)
    steps = [uninitialized(), rejected, uninitialized(), strict, uninitialized(), first,
             role(0, "hello", initial=True), read]
    rows = [{"_id": 1}]
    insert = {"insert": voters.COLL, "documents": rows, "writeConcern": {"w": "majority", "wtimeout": 20000},
              "$db": voters.DB}
    steps.append(voters.MemberStep((*voters.WIRE, "members.fence"), insert,
                                  ok(n=Number(1, True), operationTime=Bind(AFTER.name, AFTER.kind))))
    for member in ROLES[:-1]:
        query = voters.read(member, rows)
        body = {**query.request, "readConcern": {"level": "majority", "afterClusterTime": AFTER},
                "maxTimeMS": 20000}
        steps.append(replace(query, rules=(*voters.WIRE, "members.fence"), request=body))
    steps.extend(negotiate(rows))
    # These attempts cannot change the source. Recheck the configured
    # roles on all four members after the rejections.
    steps.extend([
        voters.sync_rejection("primary", HOSTS[1], 95, "upstream.primary"),
        voters.sync_rejection("passive", "absent.invalid:27017", 74, "upstream.unknown"),
        voters.sync_rejection("passive", HOSTS[2], 72, "upstream.no_indexes"),
        voters.sync_rejection("passive", HOSTS[3], 72, "upstream.arbiter_target"),
        voters.sync_rejection("arbiter", HOSTS[0], 95, "upstream.arbiter"),
    ])
    steps.extend(role(i, spelling) for i in range(len(ROLES)) for spelling in COMMANDS)
    return History(NAME, tuple(steps), replica.VOTERS)
