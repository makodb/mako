"""Owned C handles, value snapshots and application-visible settings."""

from dataclasses import dataclass

from .client import Call, Client, ClientHistory
from .stable_client import annotate
from .terms import Contains, Long, require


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
    return [optional(), versions(), declaration(), read_levels(), preferences(), write_options()]

class Schedule:
    def __init__(self, kind, prefix):
        self.kind = kind
        self.prefix = prefix
        self.calls = []

    def add(self, action, rule, args=None, **values):
        self.calls.append(local(self.kind + "_" + action, self.prefix + "_" + rule, args, **values))

    def append(self, slot, key=None, value=None, *, valid=True):
        seed = {"comment": "settings"}
        options = {**seed, key: value} if key and valid else seed
        self.add("append", "append", {"options": seed}, slot=slot, success=valid, options=options)

    def finish(self):
        return Settings("driver-settings-" + self.kind, tuple(self.calls))


def read_levels():
    schedule = Schedule("read_concern", "rc")
    add = schedule.add

    def inspect(level, slot=0):
        add("is_default", "handle", slot=slot, value=level is None)
        add("get_level", "handle", slot=slot, value=level)
        schedule.append(slot, "readConcern" if level is not None else None, {"level": level})

    add("new", "handle")
    inspect(None)
    add("set_level", "handle", {"value": "local"})
    inspect("local")
    add("copy", "handle")
    for level in ("majority", "linearizable", "available", "snapshot", "foo"):
        add("set_level", "handle", {"value": level})
        inspect(level)
    add("destroy", "handle")
    inspect("local", slot=1)
    add("destroy", "handle", slot=1)
    return schedule.finish()


def preferences():
    schedule = Schedule("read_prefs", "prefs")
    add = schedule.add

    def inspect(mode, tags=(), limit=-1, hedge=None, *, slot=0):
        add("get_mode", "mode", slot=slot, value=mode)
        add("get_tags", "tags", slot=slot, value=list(tags))
        add("get_max_staleness_seconds", "valid", slot=slot, value=Long(limit))
        add("get_hedge", "hedge", slot=slot, value=hedge or {})
        primary_ok = mode != "primary" or not (tags or hedge or limit != -1)
        add("is_valid", "valid", slot=slot, value=primary_ok and (limit == -1 or limit > 0))

    add("new", "mode", {"mode": "primary"})
    inspect("primary")
    tags = [{"region": "east"}, {"region": "west"}]
    add("set_tags", "tags", {"value": tags})
    inspect("primary", tags)
    add("add_tag", "tags", {"value": {"tier": "cold"}})
    add("add_tag", "tags")
    tags = [*tags, {"tier": "cold"}, {}]
    add("set_mode", "mode", {"mode": "secondary"})
    inspect("secondary", tags)
    add("set_max_staleness_seconds", "valid", {"value": Long(120)})
    add("set_hedge", "hedge", {"value": {"enabled": True}})
    inspect("secondary", tags, 120, {"enabled": True})
    add("copy", "mode")
    add("set_tags", "tags")
    add("set_hedge", "hedge")
    add("set_mode", "mode", {"mode": "primary"})
    inspect("primary", limit=120)
    add("set_max_staleness_seconds", "valid", {"value": Long(-1)})
    add("set_hedge", "hedge", {"value": {"enabled": False}})
    inspect("primary", hedge={"enabled": False})
    add("set_hedge", "hedge")
    for mode in ("primaryPreferred", "secondaryPreferred", "nearest"):
        add("set_mode", "mode", {"mode": mode})
        inspect(mode)
    for limit in (0, 1, 90, -1):
        add("set_max_staleness_seconds", "valid", {"value": Long(limit)})
        inspect("nearest", limit=limit)
    add("destroy", "mode")
    inspect("secondary", tags, 120, {"enabled": True}, slot=1)
    add("destroy", "mode", slot=1)
    return schedule.finish()


def write_options():
    schedule = Schedule("write_concern", "wc")
    add = schedule.add

    def inspect(w=None, journal=None, timeout=0, *, slot=0):
        tag = w if type(w) is str and w != "majority" else None
        code = -4 if tag else -3 if w == "majority" else -2 if w is None else w
        valid = not (w == 0 and journal is True)
        add("is_default", "handle", slot=slot, value=w is None and journal is None and timeout == 0)
        add("get_w", "handle", slot=slot, value=code)
        add("get_wtag", "handle", slot=slot, value=tag)
        add("get_wmajority", "handle", slot=slot, value=w == "majority")
        add("journal_is_set", "journal", slot=slot, value=journal is not None)
        add("get_journal", "journal", slot=slot, value=journal is True)
        add("is_valid", "journal", slot=slot, value=valid)
        add("is_acknowledged", "journal", slot=slot, value=w != 0 or journal is True)
        if timeout < 2**31:
            add("get_wtimeout", "timeout", slot=slot, value=timeout)
        add("get_wtimeout_int64", "timeout", slot=slot, value=Long(timeout))
        fields = {}
        if w is not None:
            fields["w"] = w
        if journal is not None:
            fields["j"] = journal
        if timeout:
            fields["wtimeout"] = Long(timeout)
        schedule.append(slot, "writeConcern", fields, valid=valid)

    add("new", "handle")
    inspect()
    add("set_w", "handle", {"value": 0})
    inspect(0)
    add("set_journal", "journal", {"value": True})
    inspect(0, True)
    add("set_w", "handle", {"value": 2})
    add("set_wtimeout", "timeout", {"value": 350})
    inspect(2, True, 350)
    add("set_wtag", "handle", {"value": "zone_east"})
    wide = 2**33 + 17
    add("set_wtimeout_int64", "timeout", {"value": Long(wide)})
    inspect("zone_east", True, wide)
    add("copy", "handle")
    add("set_wmajority", "handle", {"value": 900})
    add("set_journal", "journal", {"value": False})
    inspect("majority", False, 900)
    add("set_wtimeout", "timeout", {"value": 0})
    inspect("majority", False)
    add("destroy", "handle")
    inspect("zone_east", True, wide, slot=1)
    add("destroy", "handle", slot=1)
    return schedule.finish()
