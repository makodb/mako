"""Mandatory command events and operation outcomes on an isolated standalone."""

from dataclasses import replace

from . import api_strict_fields as api, logging, operator_trials, routing, settings, usage
from .terms import History, ok


SUITE = "monitored-admin"
PREFIX = "monitor_admin_"
NAMES = ("getLog", "setParameter", "shardingState", "top")
EXCLUDED = "client.admin_strict"


def inventory():
    # All names, arguments and the default setting are fixed before dispatch.
    return ({"getLog": "*"}, {"setParameter": 1, "logLevel": settings.DEFAULTS["logLevel"]},
            {"shardingState": 1}, {"top": 1})


def strict():
    steps = []
    for request in inventory():
        fields = {**operator_trials.failure(api.ERROR).fields, "codeName": "APIStrictError"}
        failure = replace(operator_trials.failure(api.ERROR), fields=fields)
        steps.append(api.command("api.strict", "admin", request, failure))
    return api.monitored(History(PREFIX + "strict", tuple(steps)), EXCLUDED)


def ordinary(suffix, rule, steps):
    return api.configured(History(PREFIX + suffix, tuple(steps)), rule, None)


def level():
    m = settings.Settings("monitored")
    m.get("logLevel")
    for value in (2, settings.DEFAULTS["logLevel"]):
        m.set("logLevel", value)
        m.get("logLevel")
    return ordinary("level", "client.admin_setting", m.m.steps)


def logs():
    m = logging.Logging("monitored")
    for name in ("*", "startupWarnings", "global", "rs", "global", "startupWarnings", "*"):
        m.read(name)
        if name == "rs":
            m.m.steps[-1] = replace(m.m.steps[-1], expect=operator_trials.failure(None))
    return ordinary("logs", "client.admin_logs", m.m.steps)


def totals():
    m = usage.Usage("monitored")
    m.issue({"insert": "active", "documents": [{"_id": 1, "v": 2}]})
    m.observe()
    m.issue({"find": "active", "filter": {"_id": 1}})
    m.observe()
    m.issue({"find": "idle", "filter": {"_id": 0}})
    m.observe()
    return ordinary("top", "client.admin_usage", m.finish().steps)


def histories():
    yield strict()
    yield level()
    yield logs()
    yield totals()
    step = routing.admin("route.disabled", {"shardingState": 1}, ok(enabled=False))
    yield ordinary("state", "client.admin_state", [step])
