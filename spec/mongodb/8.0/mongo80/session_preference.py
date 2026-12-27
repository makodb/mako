"""Session prose 11 with an unexhausted first batch and all read preferences."""

from dataclasses import replace

from . import replica, reshard_recovery, routing, session_buffer, stable_client, stream_members, voters
from .cursor_client import Window
from .terms import Bind, History, Kind, Long, OneOf, Ref, ok, require, same_pattern


SUITE = "session-read-prefs"
RULE = "client.session_read_prefs"
SEED = "client.session_read_seed"
MODES = ("primary", "primaryPreferred", "secondary", "secondaryPreferred", "nearest")
PROFILES = ("standalone", "replica", replica.VOTERS)
PREFIX = "driver-window_session_mode_"
ROUTED = ("mongos", "balanced")
ROUTERS = "session-routers"
INIT = "voter_session_routers"
ROUTE = "client.session_read_router"
PIN = "client.session_read_pin"


def bootstrap():
    steps = list(reshard_recovery.bootstrap(active="isolation.route_active"))
    db = routing.admin("route.database", {"enableSharding": "contract", "primaryShard": routing.SHARD}, ok())
    steps.append(reshard_recovery.route(db))
    return History(INIT, tuple(steps), replica.VOTERS)


def routed(plan):
    return plan.name.startswith(tuple(PREFIX + profile + "_" for profile in ROUTED))


def balanced(plan):
    return plan.name.startswith(PREFIX + "balanced_")


class Iteration(session_buffer.Buffer):
    def __init__(self, profile, preference):
        require(profile in (*PROFILES, *ROUTED) and preference in MODES, "read preference profile")
        Window.__init__(self, "session_mode_" + profile + "_" + preference)
        self.rule = RULE
        self.preference = preference
        self.profile = profile

    def seed(self):
        self.insert([{"_id": i} for i in range(3)], many=True)
        if self.profile in (replica.VOTERS, *ROUTED):
            step = self.calls.pop()
            event, = step.expect.fields["events"]
            concern = {"writeConcern": {"w": 3, "wtimeout": Long(8000)}}
            cmd = event["command"]
            command = replace(cmd, fields={**cmd.fields, **concern})
            result = replace(step.expect, fields={**step.expect.fields, "events": [{**event, "command": command}]})
            self.calls.append(replace(step, expect=result, rules=(*step.rules, SEED),
                                      request={**step.request, "opts": concern}))

    def record(self, api, rule, result, *, args=None, started=None, absent=()):
        if api == "collection_find_with_opts":
            args = {**args, "cursorPreference": self.preference}
        if started:
            args = {**(args or {}), "observeCursorTarget": True}
            if started["name"] == "find":
                address = Kind.NONEMPTY
                if self.profile == replica.VOTERS:
                    if self.preference in ("primary", "primaryPreferred"):
                        address = voters.MEMBERS["primary"]
                    elif self.preference in ("secondary", "secondaryPreferred"):
                        address = stream_members.SECONDARY
                    else:
                        address = OneOf(tuple(voters.MEMBERS.values()))
                self.host = address if type(address) is Ref else Ref("selectedHost")
                target = address if type(address) is Ref else Bind(self.host.name, address)
                started = {**started, "host": target, "server": Bind("selectedServer", Kind.POSITIVE)}
            else:
                started = {**started, "host": self.host, "server": Ref("selectedServer")}
        route = started and self.profile in ROUTED
        if route:
            first = started["name"] == "find"
            cmd = started["command"]
            if self.preference == "primary":
                cmd = replace(cmd, absent=(*cmd.absent, "$readPreference"))
            else:
                pref = {"mode": self.preference}
                cmd = replace(cmd, fields={**cmd.fields, "$readPreference": pref})
            args = {**args, "observeCursorService": True}
            started = {**started, "command": cmd, "service": None, "connection": Kind.POSITIVE_INT64}
            if self.profile == "balanced":
                started.update(service=Bind("service", Kind.OBJECT_ID) if first else Ref("service"),
                               connection=Bind("connection", Kind.POSITIVE_INT64) if first else Ref("connection"))
        super().record(api, rule, result, args=args, started=started, absent=absent)
        if route:
            step = self.calls[-1]
            extra = (ROUTE, PIN) if self.profile == "balanced" else (ROUTE,)
            self.calls[-1] = replace(step, rules=(*step.rules, *extra))


def history(profile, preference):
    c = Iteration(profile, preference)
    c.seed()
    c.open()
    c.batch(2)
    while not c.done:
        c.advance()
    c.close()
    plan, = stable_client.ordinary([replace(c.finish(), profile=replica.VOTERS if profile in ROUTED else profile)])
    return plan


def histories():
    for profile in PROFILES:
        for mode in MODES:
            yield history(profile, mode)


def routers():
    for profile in ROUTED:
        for mode in MODES:
            yield history(profile, mode)


def registered(plan):
    for profile in (*PROFILES, *ROUTED):
        for mode in MODES:
            if plan.name == PREFIX + profile + "_" + mode:
                return same_pattern(history(profile, mode), plan)
    return False
