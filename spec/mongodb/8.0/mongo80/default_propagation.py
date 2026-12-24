"""Read and write defaults as replicated revisions visible through two read paths."""

from dataclasses import replace

from . import defaults, replica, voters
from .histories import read_all
from .terms import Bind, History, Kind, LaterTime, Ref, Step, fail, ok, require


SUITE = "default-propagation"
WAIT = "defaults.propagate"


def keys(revision):
    return "updateOpTime" + str(revision), "updateWallClockTime" + str(revision)


class Revisions(defaults.Defaults):
    def advance(self, **options):
        """Bind the revision on the successful setter, before any getter."""
        previous = self.revision
        self.set(**options, majority=True)
        require(self.revision == previous + 1, "a successful settings update")
        step = self.model.steps.pop()
        stamp, date = keys(self.revision)
        lower = LaterTime(Ref(keys(previous)[0])) if previous else Kind.LOGICAL_TIME
        fields = {**step.expect.fields, "updateOpTime": Bind(stamp, lower),
                  "updateWallClockTime": Bind(date, Kind.WALL_TIME), "localUpdateWallClockTime": Kind.WALL_TIME}
        self.observed = True
        return replace(step, rules=(*step.rules, "defaults.revision"), expect=replace(step.expect, fields=fields))

    def snapshots(self):
        views = {}
        for cache in (True, False):
            self.get(cache)
            views[cache] = self.model.steps.pop()
        return views

    def restart(self):
        require(self.observed, "observe a revision before the flush")
        self.model.steps.extend((
            Step((*defaults.WIRE, "storage.flush"), {"fsync": 1, "$db": "admin"}, ok()),
            replace(replica.bootstrap().steps[1], reopen_before=True, preserve=keys(self.revision))))
        for view in self.snapshots().values():
            self.model.steps.append(replace(view, rules=(*view.rules, "defaults.persist")))


def recovery():
    d = Revisions("restart")
    steps = d.model.steps
    steps.append(d.advance(read={"level": "majority"}, write={"w": 2, "wtimeout": 500}))
    steps.extend(d.snapshots().values())
    d.restart()
    d.insert(1)
    d.insert(2, explicit=1)
    read_all(d.model)
    steps.append(d.advance(read={"level": "local"}, write=defaults.MAJORITY))
    d.set(write={})
    d.restart()
    d.insert(3)
    d.insert(4, explicit=2)
    read_all(d.model)
    return d.model.finish()


def member(step, destination, leader, *, previous=None, rule=None):
    request = dict(step.request)
    if destination != leader and step.command == "getDefaultRWConcern":
        request["$readPreference"] = {"mode": "secondary"}
    rules = (*step.rules, rule) if rule else step.rules
    return voters.MemberStep(**vars(replace(step, rules=rules, request=request, pending=previous)), via=destination)


def propagation():
    d = Revisions("propagation")
    views = d.snapshots()
    steps = [member(view, role, "primary") for role in voters.ROLES for view in views.values()]
    # Slot names are fixed before the first write. The right-hand
    # secondary takes over after revision two has reached every member.
    for leader, level, w in (("primary", "majority", 2), ("primary", "local", 1),
                             ("right", "available", "majority")):
        if leader == "right":
            steps.extend(voters.elect_right())
            for role in voters.ROLES:
                for view in views.values():
                    steps.append(member(view, role, leader, rule="defaults.election"))
        update = d.advance(read={"level": level}, write={"w": w, "wtimeout": 5000})
        steps.append(member(update, leader, leader))
        old, views = views, d.snapshots()
        for role in voters.ROLES:
            # An uncached lookup may itself refresh a local cache. Exercise
            # both orders, and require a steady second read through each path.
            order = (False, True) if role == "left" else (True, False)
            for cached in order:
                prior = None if role == leader else old[cached].expect
                steps.append(member(views[cached], role, leader, previous=prior, rule=WAIT))
        for role in voters.ROLES:
            if role != leader:
                other = {"level": "majority" if level == "local" else "local"}
                denied = Step((*defaults.WIRE, "defaults.secondary"),
                              {"setDefaultRWConcern": 1, "defaultReadConcern": other, "$db": "admin"}, fail(10107))
                steps.append(member(denied, role, leader))
        for role in voters.ROLES:
            for view in views.values():
                steps.append(member(view, role, leader, rule="defaults.stable"))
    return History("defaults_propagation", tuple(steps), replica.VOTERS)
