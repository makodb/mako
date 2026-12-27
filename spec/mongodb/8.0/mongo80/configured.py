"""Fixed, non-secret startup inputs for an isolated standalone server."""

from dataclasses import replace

from .logging import Logging
from .settings import WIRE
from .terms import Contains, Number, Step, ok, require

STARTUP = {
    "allowDiskUseByDefault": False,
    "notablescan": True,
    "logComponentVerbosity": {"command": 3, "storage": {"journal": 1}},
}


def encode(value):
    if type(value) is dict:
        return "{" + ", ".join(k + ": " + encode(v) for k, v in value.items()) + "}"
    if type(value) is bool:
        return "true" if value else "false"
    require(type(value) is int, "integer verbosity")
    return str(value)


def arguments():
    return tuple(arg for k, v in STARTUP.items() for arg in ("--setParameter", k + "=" + encode(v)))


class Configured(Logging):
    def __init__(self, name):
        super().__init__("configured_" + name)
        self.reset()

    def reset(self):
        for key, value in STARTUP.items():
            if key == "logComponentVerbosity":
                self.apply(value)
            else:
                self.values[key] = value

    def inspect(self, reopen=False):
        if reopen:
            # All changed levels must be reinitialized, including ones not in the patch.
            self.levels = dict.fromkeys(self.levels, -1)
            self.values["logLevel"] = 0
            self.reset()
        self.components(details=True)
        step = self.m.steps.pop()
        rule = "settings.reapply" if reopen else "settings.startup"
        self.m.steps.append(replace(step, rules=(*step.rules, rule), reopen_before=reopen))
        for key in ("allowDiskUseByDefault", "notablescan", "logLevel"):
            self.get(key, details=True)
            step = self.m.steps.pop()
            self.m.steps.append(replace(step, rules=(*step.rules, rule)))

    def change(self):
        self.set("allowDiskUseByDefault", True)
        self.set("notablescan", False)
        self.configure({"verbosity": 1, "query": 2, "command": -1, "storage": {"journal": 0}})
        self.components()
        self.get("allowDiskUseByDefault")
        self.get("notablescan")
        self.get("logLevel")

    def finish(self):
        return replace(self.m.finish(), profile="configured")


def startup(reopen):
    m = Configured("restart" if reopen else "read")
    m.inspect()
    if not reopen:
        m.m.issue({"insert": "items", "documents": [{"_id": 1, "tag": "x"}]})
        m.find({"tag": "x"})
        m.find({})
    m.change()
    if reopen:
        m.inspect(reopen=True)
    else:
        m.find({"tag": "x"})
    return m.finish()


def selections():
    m = Logging("selection")
    for selector in ("*", {"allParameters": True}, {"allParameters": True, "showDetails": True},
                     {"allParameters": True, "setAt": "startup"}, {"allParameters": True, "setAt": "runtime"}):
        detail = type(selector) is dict and selector.get("showDetails", False)
        at = selector.get("setAt") if type(selector) is dict else None
        request = {"getParameter": selector, "$db": "admin"}
        if selector == "*":
            request["logLevel"] = 1
        fields = {"logLevel": Number(0, True), "allowDiskUseByDefault": True,
                  "transactionLifetimeLimitSeconds": Number(60, True)}
        startup_only = "localLogicalSessionTimeoutMinutes"
        if at != "runtime":
            fields[startup_only] = Number(30, True)
        if detail:
            fields = {k: Contains({"value": v, "settableAtRuntime": k != startup_only,
                                   "settableAtStartup": True}) for k, v in fields.items()}
        expected = ok(**fields)
        if at == "runtime":
            expected = replace(expected, absent=(*expected.absent, startup_only))
        rule = "settings.filter" if at else "settings.all"
        m.m.steps.append(Step((*WIRE, rule), request, expected))
    return m.m.finish()
