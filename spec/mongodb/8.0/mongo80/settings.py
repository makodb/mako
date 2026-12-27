"""Documented runtime parameters in a fresh standalone process."""

from .model import Model
from .stable import STRICT, error
from .terms import Contains, Number, Step, fail, ok, require

DEFAULTS = {"logLevel": 0, "allowDiskUseByDefault": True, "transactionLifetimeLimitSeconds": 60}
WIRE = ("wire.frame", "wire.body")


class Settings:
    def __init__(self, name):
        self.m = Model("settings_" + name, "items", "catalog_settings_" + name)
        self.values = dict(DEFAULTS)

    def get(self, key, *, details=False, marker=1, database="admin", comment=None, restart=False):
        require(key in self.values and type(details) is bool and type(marker) is int,
                "a selected setting with an integer marker")
        rules = [*WIRE, "settings.read"]
        if restart:
            require(self.values != DEFAULTS, "modify a setting before restarting")
            self.values = dict(DEFAULTS)
            rules.append("settings.restart")
        body = {"getParameter": {"showDetails": True} if details else 1, key: marker, "$db": database}
        if comment is not None:
            body["comment"] = comment
        if database != "admin":
            rules.append("settings.database")
            reply = fail()
        else:
            value = self.values[key]
            if type(value) is int:
                value = Number(value, True)
            if details:
                rules.append("settings.details")
                value = Contains({"value": value, "settableAtRuntime": True, "settableAtStartup": True})
            reply = ok(**{key: value})
        self.m.steps.append(Step(tuple(rules), body, reply, reopen_before=restart))

    def set(self, key, value, *, strict=False):
        body = {"setParameter": 1, key: value, "$db": "admin"}
        rules = [*WIRE]
        if key in ("allowDiskUseByDefault", "notablescan"):
            require(type(value) is bool, "boolean parameter")
        elif key == "logLevel":
            require(type(value) is int and 0 <= value <= 5, "log verbosity")
        else:
            require(key == "transactionLifetimeLimitSeconds" and type(value) is int and 0 <= value <= 60,
                    "bounded transaction lifetime example")
        if strict:
            rules.extend(("settings.strict", "api.strict"))
            body.update(STRICT)
            reply = error("api.strict")
        elif key == "transactionLifetimeLimitSeconds" and value == 0:
            rules.append("settings.minimum")
            reply = fail()
        else:
            self.values[key] = value
            rules.append("settings.write")
            reply = ok()
        self.m.steps.append(Step(tuple(rules), body, reply))

    def find(self, selector):
        require(len(selector) <= 1 and "notablescan" in self.values, "simple scan decision")
        source = self.m
        cmd = {"find": source.collection, "filter": selector}
        rules = [*WIRE]
        keys = [i["key"] for i in source.state.catalog.indexes.values()]
        if self.values["notablescan"] and selector and {next(iter(selector)): 1} not in keys:
            source.steps.append(Step((*rules, "settings.no_scan"), {**cmd, "$db": source.database}, fail()))
        else:
            source.issue(cmd)
            step = source.steps.pop()
            source.steps.append(Step((*step.rules, "settings.find"), step.request, step.expect))


def histories():
    m = Settings("read")
    for key in DEFAULTS:
        m.get(key, comment={"purpose": "diagnostic"})
        m.get(key, details=True, marker=0)
    m.get("logLevel", database="user")
    m.get("logLevel")
    yield m.m.finish()

    for key, changed in (("logLevel", 2), ("allowDiskUseByDefault", False),
                         ("transactionLifetimeLimitSeconds", 30)):
        m = Settings(key)
        m.get(key)
        m.set(key, changed, strict=True)
        m.get(key)
        m.set(key, changed)
        m.get(key, details=True)
        if key == "transactionLifetimeLimitSeconds":
            m.set(key, 0)
            m.get(key)
        m.set(key, DEFAULTS[key])
        m.get(key, marker=0)
        yield m.m.finish()

    m = Settings("scan")
    m.m.issue({"insert": "items", "documents": [{"_id": 1, "v": 2}]})
    m.set("notablescan", True)
    m.get("notablescan")
    m.find({"v": 2})
    m.find({})
    m.find({"_id": 1})
    m.m.issue({"createIndexes": "items", "indexes": [{"key": {"v": 1}, "name": "by_v"}]})
    m.find({"v": 2})
    m.m.issue({"dropIndexes": "items", "index": "by_v"})
    m.find({"v": 2})
    m.set("notablescan", False)
    m.find({"v": 2})
    yield m.m.finish()


def recovery():
    m = Settings("restart")
    m.get("allowDiskUseByDefault")
    m.set("allowDiskUseByDefault", False)
    m.get("allowDiskUseByDefault")
    m.get("allowDiskUseByDefault", restart=True)
    yield m.m.finish()
