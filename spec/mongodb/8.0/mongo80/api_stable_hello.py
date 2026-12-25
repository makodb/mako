"""Strict version-one hello on an initial wire greeting and a configured C connection."""

from . import api_strict_fields as api, declared_hello as declared, hello_fields as greeting, operator_trials
from .terms import History


SUITE = "stable-hello-options"
PREFIX = "api_stable_hello_"
OPTIONS = "api.stable_hello"
META = "api.stable_client_metadata"
MARKER = "api.stable_marker"
CLIENT = "client.stable_hello"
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


def histories(*, driver):
    for field in EXTERNAL:
        yield ordinary(field, driver=driver)
    if not driver:
        yield ordinary("internalClient", driver=False)
        yield metadata()


def independent(plan, index):
    # The first wire reply binds the connection. Each subsequent
    # observation uses only that binding. The C settings must succeed.
    return 2 <= index < len(plan.steps)
