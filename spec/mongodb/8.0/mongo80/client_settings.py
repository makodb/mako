"""Owned C handles, value snapshots and application-visible settings."""

from dataclasses import dataclass

from .client import Call, Client, ClientHistory
from .stable_client import annotate
from .terms import Contains, require


@dataclass(frozen=True)
class Settings(ClientHistory):
    """Two slots per handle kind in a new client process."""


def local(api, rule, args=None, *, slot=0, success=True, **result):
    require(type(slot) is int and slot in (0, 1), "original or copied setting")
    request = {"api": "mongoc_" + api, "settingsSlot": slot, **(args or {})}
    expected = Contains({"success": success, "events": [], **result}, ("error",))
    return Call(("client." + rule,), None, request, expected)


def optional():
    calls = []

    def add(action, args=None, **kwargs):
        calls.append(local("optional_" + action, "option_value", args, **kwargs))

    def inspect(slot, value):
        add("is_set", slot=slot, value=value is not None)
        add("value", slot=slot, value=value is True)

    add("init")
    inspect(0, None)
    add("init", slot=1)
    add("copy")
    inspect(1, None)
    add("set_value", {"value": False})
    inspect(0, False)
    add("copy")
    add("set_value", {"value": True})
    inspect(0, True)
    inspect(1, False)
    add("copy")
    add("init")
    inspect(0, None)
    inspect(1, True)
    return Settings("driver-optional", tuple(calls))


def versions():
    calls = []
    for version in ("", "0", "01", "1 ", "2", "8.0", "1"):
        valid = version == "1"
        calls.append(local("server_api_version_from_string", "version_name", {"text": version},
                           success=valid, unchanged=not valid, isV1=valid))
    for allowed in (True, False):
        calls.append(local("server_api_version_to_string", "version_name", {"known": allowed},
                           value="1" if allowed else None))
    return Settings("driver-api-names", tuple(calls))


def declaration():
    calls = []

    def add(action, args=None, **kwargs):
        rule = "api_handle_copy" if action == "copy" else "api_handle"
        calls.append(local("server_api_" + action, rule, args, **kwargs))

    def inspect(slot, strict, deprecation):
        add("get_version", slot=slot, isV1=True)
        for field, value in (("strict", strict), ("deprecation_errors", deprecation)):
            add("get_" + field, slot=slot, present=value is not None, value=value is True)

    add("new")
    inspect(0, None, None)
    add("strict", {"value": False})
    inspect(0, False, None)
    add("deprecation_errors", {"value": True})
    add("copy")
    add("strict", {"value": True})
    add("deprecation_errors", {"value": False})
    inspect(0, True, False)
    add("destroy")
    inspect(1, False, True)
    calls.append(local("client_set_server_api", "api_handle_copy", slot=1))
    add("strict", {"value": True}, slot=1)
    add("deprecation_errors", {"value": False}, slot=1)
    inspect(1, True, False)
    add("destroy", slot=1)
    installed = {"version": "1", "strict": False, "deprecationErrors": True}
    client = Client("copied_api")
    client.insert([{"_id": 9}])
    client.find({"_id": 9})
    calls.extend(annotate(step, installed) for step in client.calls)
    return Settings("driver-api-ownership", tuple(calls))


def histories():
    return [optional(), versions(), declaration()]
