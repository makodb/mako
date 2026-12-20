"""One process with global and nested component verbosity settings."""

from copy import deepcopy

from .settings import Settings, WIRE
from .terms import Bind, Contains, Kind, Labels, LogEntries, Metric, Ref, Step, fail, ok, require


class Logging(Settings):
    def __init__(self, name):
        super().__init__("logging_" + name)
        self.lines = {}
        self.levels = {name: -1 for name in ("command", "query", "storage", "storage.journal")}

    def read(self, name):
        request = {"getLog": name, "$db": "admin"}
        if name == "*":
            rule = "log.names"
            reply = ok(names=Labels(("global", "startupWarnings"), ("rs",)))
        elif name == "rs":
            rule = "log.removed"
            reply = fail()
        else:
            require(name in ("global", "startupWarnings"), "named log")
            rule = "log.entries"
            previous = self.lines.get(name)
            size = Bind("logLines" + str(len(self.m.steps)), Metric(previous) if previous else Kind.NONNEGATIVE)
            self.lines[name] = Ref(size.name)
            reply = ok(totalLinesWritten=size, log=LogEntries(self.lines[name]))
        self.m.steps.append(Step((*WIRE, rule), request, reply))

    def components(self, details=False):
        request = {"getParameter": {"showDetails": True} if details else 1,
                   "logComponentVerbosity": 1, "$db": "admin"}
        snapshot = {"verbosity": self.values["logLevel"]}
        for name in ("query", "command"):
            snapshot[name] = Contains({"verbosity": self.levels[name]})
        journal = Contains({"verbosity": self.levels["storage.journal"]})
        snapshot["storage"] = Contains({"verbosity": self.levels["storage"], "journal": journal})
        result = Contains(snapshot)
        if details:
            result = Contains({"value": result, "settableAtStartup": True, "settableAtRuntime": True})
        self.m.steps.append(Step((*WIRE, "log.components"), request, ok(logComponentVerbosity=result)))

    def apply(self, change):
        def apply(settings, parent=""):
            require(type(settings) is dict and settings, "verbosity controls")
            for key, level in settings.items():
                path = parent if key == "verbosity" else (parent + "." if parent else "") + key
                if type(level) is dict and key != "verbosity":
                    apply(level, path)
                else:
                    require(type(level) is int and (-1 if path else 0) <= level <= 5, "verbosity range")
                    if path:
                        require(path in self.levels, "unknown component")
                        self.levels[path] = level
                    else:
                        self.values["logLevel"] = level
        apply(change)

    def configure(self, change):
        self.apply(change)
        request = {"setParameter": 1, "logComponentVerbosity": deepcopy(change), "$db": "admin"}
        self.m.steps.append(Step((*WIRE, "log.configure"), request, ok()))


def histories():
    log = Logging("buffer")
    for key in ("*", "startupWarnings", "global", "rs", "global"):
        log.read(key)
    yield log.m.finish()

    log = Logging("level")
    log.read("global")
    log.set("logLevel", 2)
    log.m.issue({"insert": "items", "documents": [{"_id": 1}]})
    log.m.issue({"find": "items"})
    log.read("global")
    log.set("logLevel", 0)
    log.read("global")
    yield log.m.finish()

    log = Logging("components")
    log.components()
    log.configure({"verbosity": 1, "query": 2, "command": {"verbosity": 3},
                   "storage": {"verbosity": 2, "journal": {"verbosity": 1}}})
    log.get("logLevel")
    log.components()
    log.configure({"command": -1, "storage": {"journal": -1}})
    log.components()
    log.set("logLevel", 2)
    log.components()
    log.configure({"verbosity": 0, "query": -1, "storage": -1})
    log.components()
    yield log.m.finish()
