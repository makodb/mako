"""Administrative transitions on one initialized, unsharded primary."""

from dataclasses import replace

from .histories import read_all
from .model import Model
from .replica import MEMBER, SET_NAME, simple_admin
from .snapshot import majority
from .terms import Bind, ConfigReplyVersion, ConfigVersion, Contains, Kind, Number, Ref, Step, TimeFloor, fail, ok, require


class Primary:
    def __init__(self, name):
        self.model = Model("topology_" + name, "items", "primary_" + name, profile="replica")
        self.bound = False
        self.confirmed = False
        self.version = ConfigVersion(Ref("version"))
        self.tags = {}

    def confirm(self):
        majority(self.model, {"insert": self.model.collection,
                              "documents": [{"_id": len(self.model.state.data) + 1}]})
        self.confirmed = True

    def admin(self, rule, request, result):
        self.model.steps.append(Step(("wire.frame", "wire.body", rule),
                                     {**request, "$db": "admin"}, result))

    def config(self, commitment=None):
        request = {"replSetGetConfig": 1, "comment": {"revision": self.version.offset}}
        if commitment is not None:
            require(type(commitment) is bool, "boolean commitmentStatus")
            request["commitmentStatus"] = commitment
        spec = {"_id": 0, "host": MEMBER, "arbiterOnly": False, "buildIndexes": True,
                "hidden": False, "priority": Number(1), "secondaryDelaySecs": Number(0, True),
                "votes": Number(1, True), "tags": self.tags}
        version = self.version if self.bound else Bind("version", Kind.POSITIVE)
        self.bound = True
        cfg = Contains({"_id": SET_NAME, "version": ConfigReplyVersion(version), "members": [Contains(spec)],
                        "protocolVersion": Number(1, True), "writeConcernMajorityJournalDefault": True})
        result = ok(config=cfg)
        if commitment:
            result = ok(config=cfg, commitmentStatus=True if self.confirmed else Kind.BOOLEAN)
        else:
            result = replace(result, absent=(*result.absent, "commitmentStatus"))
        rule = "topology.committed" if self.confirmed and commitment else "topology.config"
        self.admin(rule, request, result)

    def status(self):
        require(self.bound, "identify configuration first")
        one = Number(1, True)
        sync = {"syncSourceHost": "", "syncSourceId": Number(-1, True)}
        member = Contains({"_id": 0, "name": MEMBER, "self": True, "state": 1, "stateStr": "PRIMARY",
                           "health": Number(1), "configVersion": self.version, **sync})
        self.admin("topology.status", {"replSetGetStatus": 1},
                   ok(set=SET_NAME, myState=1, date=Kind.WALL_TIME, term=Kind.POSITIVE,
                      members=[member], votingMembersCount=one, writableVotingMembersCount=one,
                      majorityVoteCount=one, writeMajorityCount=one, **sync))

    def times(self):
        require(self.model.state.data, "majority write before observing optimes")

        def optime(stamp=Kind.LOGICAL_TIME):
            return Contains({"ts": stamp, "t": Kind.NONNEGATIVE})

        times = Contains({"readConcernMajorityOpTime": optime(Bind("readAt", Kind.LOGICAL_TIME)),
                          "lastCommittedOpTime": optime(TimeFloor(Ref("readAt"))),
                          "appliedOpTime": optime(), "durableOpTime": optime(), "writtenOpTime": optime(),
                          "lastCommittedWallTime": Kind.WALL_TIME, "lastAppliedWallTime": Kind.WALL_TIME,
                          "lastDurableWallTime": Kind.WALL_TIME, "lastWrittenWallTime": Kind.WALL_TIME})
        member = Contains({"self": True, "optime": optime(), "optimeWritten": optime(),
                           "optimeWrittenDate": Kind.WALL_TIME, "lastWrittenWallTime": Kind.WALL_TIME})
        self.admin("topology.optimes", {"replSetGetStatus": 1}, ok(set=SET_NAME, optimes=times, members=[member]))

    def hello(self):
        require(self.bound, "identify configuration first")
        tags = {"tags": self.tags} if self.tags else {}
        self.admin("topology.hello", {"hello": 1},
                   ok(setName=SET_NAME, setVersion=self.version, isWritablePrimary=True, secondary=False,
                      hosts=[MEMBER], primary=MEMBER, me=MEMBER, **tags))

    def reconfigure(self, *, region=None, invalid=None):
        require(self.bound and self.confirmed and (region is None) != (invalid is None),
                "one change after a confirmed majority write")
        next_version = ConfigVersion(self.version.initial, self.version.offset + 1)
        spec = {"_id": 0, "host": MEMBER, "tags": self.tags}
        if invalid is not None:
            require(invalid in ("votes", "buildIndexes"), "one incompatible member option")
            spec[invalid] = 0 if invalid == "votes" else False
            spec["priority"] = 1
        else:
            require(region in ("east", "west"), "test region")
            self.version = next_version
            self.confirmed = False
            self.tags = {"region": region}
            spec["tags"] = self.tags
        cfg = {"_id": SET_NAME, "members": [spec], "version": next_version}
        self.admin("topology.invalid" if invalid else "topology.reconfigure",
                   {"replSetReconfig": cfg, "force": False, "maxTimeMS": 30000},
                   fail() if invalid else ok())


def histories():
    p = Primary("inspect")
    for setting in (None, True, False):
        p.config(setting)
    p.status()
    p.hello()
    yield p.model.finish()

    p = Primary("optimes")
    p.confirm()
    p.times()
    yield p.model.finish()

    p = Primary("tags")
    p.confirm()
    p.config(True)
    for region in ("east", "west"):
        p.reconfigure(region=region)
        p.confirm()
        p.config(True)
        p.hello()
        p.status()
        read_all(p.model)
    yield p.model.finish()

    p = Primary("invalid")
    p.confirm()
    p.config(True)
    for option in ("votes", "buildIndexes"):
        p.reconfigure(invalid=option)
        p.config(True)
        p.hello()
    yield p.model.finish()

    for key, commands in (
        ("maintenance", [{"replSetMaintenance": True}, {"replSetMaintenance": False}]),
        ("sync", [{"replSetSyncFrom": MEMBER}]),
        ("stepdown", [{"replSetStepDown": 10, "secondaryCatchUpPeriodSecs": 0, "force": False}]),
    ):
        p = Primary(key)
        p.config(True)
        for command in commands:
            p.admin("topology." + key, command, fail())
            p.hello()
            p.status()
        yield p.model.finish()


def clients():
    p = Primary("client")
    p.config(True)
    p.status()
    p.config(False)
    yield simple_admin("topology", "client.topology", p.model.steps)
