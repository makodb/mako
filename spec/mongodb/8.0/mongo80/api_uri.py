"""Versioned API settings are client options, never connection string options."""

from dataclasses import replace

from . import api_peer, stable_client
from .client import Client
from .terms import require, same_pattern


SUITE = "api-uri"
PREFIX = "driver-api_uri_"
RULE = "client.api_uri"
SETTING = "apiUriOptions"
OPTIONS = {
    "baseline": "",
    "server": "serverApi=1",
    "server_version": "serverApiVersion=1",
    "version": "apiVersion=1",
    "strict": "apiStrict=true",
    "deprecation": "apiDeprecationErrors=true",
    "bundle": "apiVersion=2&apiStrict=false&apiDeprecationErrors=false",
    "folded": "APIVERSION=1&ApiStrict=true&ApiDeprecationErrors=true",
}


def trial(label, index):
    config = api_peer.CONFIGS[index]
    text = OPTIONS[label]
    c = Client(f"api_uri_{label}_{index}")
    if config is not None:
        c.calls.append(stable_client.configure(config))
    rule = "client.api_omitted" if config is None else "client.api_declared"
    c.calls.append(api_peer.command({"ping": 1}, config, ("client.api_ping", "client.monitor", rule, RULE)))
    c.find({"_id": 7})
    call = stable_client.annotate(c.calls[-1], config)
    c.calls[-1] = replace(call, rules=(*call.rules, RULE))
    first = c.calls[0]
    result = {**first.expect.fields, "unsupportedUriOptions": len(text.split("&")) if text else 0}
    c.calls[0] = replace(first, request={**first.request, SETTING: text},
                         expect=replace(first.expect, fields=result))
    return c.finish()


def histories():
    for name in OPTIONS:
        for index in range(len(api_peer.CONFIGS)):
            yield trial(name, index)


def selected(plan):
    return (plan.name.startswith(PREFIX) or
            any(SETTING in s.request or RULE in s.rules for s in plan.steps))


def option_text(plan):
    # Do not pass arbitrary URI material supplied by a plan to the C adapter.
    for name, text in OPTIONS.items():
        for index in range(len(api_peer.CONFIGS)):
            if plan.name == PREFIX + name + "_" + str(index):
                require(same_pattern(plan, trial(name, index)), "exact API connection string history")
                return text
    raise ValueError("unregistered API connection string history")
