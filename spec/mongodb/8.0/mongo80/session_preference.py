"""Session prose 11 with an unexhausted first batch and all read preferences."""

from dataclasses import replace

from . import replica, session_buffer, stable_client, stream_members, voters
from .cursor_client import Window
from .terms import Bind, Kind, Long, OneOf, Ref, require, same_pattern


SUITE = "session-read-prefs"
RULE = "client.session_read_prefs"
SEED = "client.session_read_seed"
MODES = ("primary", "primaryPreferred", "secondary", "secondaryPreferred", "nearest")
PROFILES = ("standalone", "replica", replica.VOTERS)
PREFIX = "driver-window_session_mode_"


class Iteration(session_buffer.Buffer):
    def __init__(self, profile, preference):
        require(profile in PROFILES and preference in MODES, "read preference profile")
        Window.__init__(self, "session_mode_" + profile + "_" + preference)
        self.rule = RULE
        self.preference = preference
        self.profile = profile

    def seed(self):
        self.insert([{"_id": i} for i in range(3)], many=True)
        if self.profile == replica.VOTERS:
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
        super().record(api, rule, result, args=args, started=started, absent=absent)


def history(profile, preference):
    c = Iteration(profile, preference)
    c.seed()
    c.open()
    c.batch(2)
    while not c.done:
        c.advance()
    c.close()
    plan, = stable_client.ordinary([replace(c.finish(), profile=profile)])
    return plan


def histories():
    for profile in PROFILES:
        for mode in MODES:
            yield history(profile, mode)


def registered(plan):
    return any(p.name == plan.name and same_pattern(p, plan) for p in histories())
