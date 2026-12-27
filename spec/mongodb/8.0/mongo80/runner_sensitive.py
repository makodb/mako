"""Unified runner filters, applied after independent libmongoc redaction."""

from dataclasses import dataclass, replace

from . import api_peer, apm, private_events
from .client import ClientHistory
from .terms import ok, require


SUITE = "observeSensitiveCommands"
RULE = "client.runner_sensitive"
SETTINGS = (True, False, None)
CASES = {3: (("hello",), True), 4: (("hello",), False),
         5: (("ismaster", "isMaster"), True), 6: (("ismaster", "isMaster"), False)}


@dataclass(frozen=True)
class Program(ClientHistory):
    settings: tuple = SETTINGS
    width: int = 0


def command(name, sensitive, actor, position, setting):
    body = {name: 1}
    if sensitive:
        body["speculativeAuthenticate"] = {"saslStart": 1}
    call = api_peer.command(body, None, (RULE, "client.apm_pair"))
    visible = private_events.visible(body)
    role = "isWritablePrimary" if name == "hello" else "ismaster"
    result = ok(**{role: True})
    event, = call.expect.fields["events"]
    event = {**event, "database": SUITE, "command": event["command"] if visible else {}}
    reply = result if visible else {}
    callbacks = apm.pair(event, position, reply, None, scope=actor + "_")
    observed = []
    if visible or setting is True:
        observed = [{"commandStartedEvent": {"commandName": name, "command": event["command"]}},
                    {"commandSucceededEvent": {"commandName": name, "reply": reply}}]
    fields = {**call.expect.fields, "events": [event], "callbacks": callbacks, "reply": result,
              "observed": {actor: observed}}
    # The public manual indexes both legacy spellings under hello. Preserve
    # the actual spelling in the request and in both event channels.
    return replace(call, command="hello", request={**call.request, "database": SUITE, "observeApm": True},
                   expect=replace(call.expect, fields=fields))


def program(index):
    require(type(index) is int and index in CASES, "ordinary runner greeting")
    names, sensitive = CASES[index]
    steps = []
    for i, setting in enumerate(SETTINGS):
        steps.extend(apm.registration(api) for api in (apm.NEW, *apm.HOOKS[:2], apm.INSTALL, apm.FREE))
        steps.extend(command(name, sensitive, f"client{i}", j, setting) for j, name in enumerate(names))
        steps.append(apm.registration(apm.INSTALL, clear=True))
    return Program(f"driver-runner_sensitive_{index}", tuple(steps), width=len(steps) // len(SETTINGS))


def histories():
    return [program(i) for i in CASES]
