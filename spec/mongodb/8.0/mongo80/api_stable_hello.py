"""Strict version-one hello on an initial wire greeting and a configured C connection."""

from dataclasses import replace

from . import api_peer, api_strict_fields as api, apm, declared_hello as declared, hello_fields as greeting
from . import operator_trials
from .client import ClientHistory
from .terms import Contains, History, Kind, Ref, SameInteger


SUITE = "stable-hello-options"
PREFIX = "api_stable_hello_"
OPTIONS = "api.stable_hello"
META = "api.stable_client_metadata"
MARKER = "api.stable_marker"
CLIENT = "client.stable_hello"
REPEATED = "client.stable_metadata_repeat"
HIDDEN = "client.stable_marker_hidden"
VISIBLE = "client.stable_plain_greeting"
OBSERVED = "driver-" + PREFIX + "observed"
EXTERNAL = ("compression", "forShell", "hangUpOnStepDown", "helloOk", "hostInfo", "loadBalanced",
            "saslSupportedMechs", "topologyVersion")
METADATA = {**greeting.BASE, "application": {"name": "stable-初"}}


def hello(options, *, driver, repeat=False, rule=OPTIONS):
    reply = declared.command(options, driver=driver, repeat=repeat).expect
    return api.command(rule, "admin", {"hello": 1, **options}, reply)


def ordinary(field, *, driver):
    # A topology version and its wait bound travel together. The zero
    # process identifier describes no earlier observation of this process.
    trial = hello(declared.CASES[field], driver=driver)
    control = hello({}, driver=driver, repeat=True)
    plan = History(PREFIX + field, (trial, control))
    return api.monitored(plan, CLIENT) if driver else plan


def metadata():
    original = hello({"client": METADATA}, driver=False, rule=META)
    changed = {**METADATA, "application": {"name": "second"}}
    repeated = api.command(META, "admin", {"hello": 1, "client": changed}, operator_trials.failure(186))
    marker = hello({"speculativeAuthenticate": {"saslStart": 1}}, driver=False, repeat=True, rule=MARKER)
    follow = hello({}, driver=False, repeat=True)
    # The diagnostic command has its own API restrictions and receives
    # no stable credit. Check the original name and connection after use.
    inspect = greeting.inspect(METADATA)
    return History(PREFIX + "metadata", (original, inspect, repeated, follow, marker, inspect))


def observed():
    steps = apm.start(api.CONFIG)
    # The driver's initial connection already supplied its metadata.
    repeated = api_peer.command({"hello": 1, "client": METADATA}, api.CONFIG, (REPEATED, "client.api_declared"))
    event, = repeated.expect.fields["events"]
    rejection = operator_trials.failure(186)
    failed = operator_trials.server_failure(rejection, event)
    steps.append(apm.observe(replace(repeated, expect=failed), 1, rejection, failure=failed.fields["error"]))

    for i, hidden in enumerate((False, True, False), 2):
        options = {"speculativeAuthenticate": {"saslStart": 1}} if hidden else {}
        rules = (HIDDEN,) if hidden else (CLIENT, VISIBLE, "client.api_declared")
        call = api_peer.command({"hello": 1, **options}, api.CONFIG, rules)
        event, = call.expect.fields["events"]
        if hidden:
            event = {**event, "command": {}}
        else:
            body = event["command"]
            omitted = (*body.absent, "client", "internalClient", "speculativeAuthenticate")
            event = {**event, "command": replace(body, absent=omitted)}
        reply = declared.command(options, driver=True).expect
        identity = SameInteger(Ref("connection", Kind.POSITIVE))
        reply = replace(reply, fields={**reply.fields, "connectionId": identity})
        # The public helper result remains available when both callbacks redact.
        result = Contains({"success": True, "events": [event], "reply": reply}, ("error",))
        steps.append(apm.observe(replace(call, expect=result), i, {} if hidden else reply))
    steps.append(apm.registration(apm.INSTALL, clear=True))
    return ClientHistory(OBSERVED, tuple(steps))


def histories(*, driver):
    for field in EXTERNAL:
        yield ordinary(field, driver=driver)
    if driver:
        yield observed()
    else:
        yield ordinary("internalClient", driver=False)
        yield metadata()


def independent(plan, index):
    if plan.name == OBSERVED:
        # The initial greeting binds both connection and server for subsequent callbacks.
        return len(plan.steps) - 4 <= index < len(plan.steps)
    # The first wire reply binds the connection. Each subsequent
    # observation uses only that binding. The C settings must succeed.
    return 2 <= index < len(plan.steps)
