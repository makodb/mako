"""Configuration transitions independent of which individual requests get sampled."""

from dataclasses import replace

from . import replica
from .client import simple_commands
from .model import Model
from .placement import cursor
from .routing import admin
from .terms import Contains, IfPresent, NamespaceIn, Number, OneOf, SourceReview, fail, ok, require

COMMAND = "configureQueryAnalyzer"
STAGE = "$listSampledQueries"
OFF = {"mode": "off"}


def full(rate):
    return {"mode": "full", "samplesPerSecond": rate}


def active(rate):
    return Contains({"mode": "full", "samplesPerSecond": Number(rate)})


class Sampling:
    def __init__(self, label, profile="replica"):
        self.m = Model("sampler_" + label, "docs", "catalog_sampler_" + label, profile=profile)
        self.m.issue({"create": self.m.collection})
        self.rate = None
        self.reconfigured = False

    @property
    def ns(self):
        return self.m.database + "." + self.m.collection

    def configure(self, options):
        require(self.m.state.catalog.exists and set(options) <= {"mode", "samplesPerSecond"},
                "ordinary collection and documented settings")
        command = {COMMAND: self.ns, **options}
        mode = options.get("mode")
        rate = options.get("samplesPerSecond")
        require(rate is None or type(rate) is float and rate != 0.0, "double rate away from ambiguous zero")
        if self.m.profile == "standalone":
            rule, expected = "sampler.deployment", fail()
        elif mode not in ("off", "full") or mode == "full" and (rate is None or not 0 < rate <= 50):
            rule, expected = "sampler.invalid", fail()
        else:
            next_rate = rate if mode == "full" else None
            current = active(next_rate) if next_rate else Contains(OFF)
            if self.rate is None:
                require(next_rate, "enable sampling first")
                if self.reconfigured:
                    rule = "sampler.reset"
                    expected = ok(newConfiguration=current, oldConfiguration=IfPresent(Contains(OFF)))
                else:
                    rule = "sampler.start"
                    expected = ok(newConfiguration=current)
                    expected = replace(expected, absent=(*expected.absent, "oldConfiguration"))
            else:
                rule = "sampler.ignored" if mode == "off" and rate is not None else "sampler.change"
                expected = ok(oldConfiguration=active(self.rate), newConfiguration=current)
            self.rate = next_rate
            self.reconfigured = True
        self.m.steps.append(admin(rule, command, expected))

    def reset(self, rename):
        require(self.rate and type(rename) is bool, "active sampler and DDL transition")
        if rename:
            self.m.issue({"renameCollection": self.ns, "to": self.m.database + ".moved"})
        else:
            self.m.issue({"drop": self.m.collection})
            self.m.issue({"create": self.m.collection})
        self.rate = None

    def empty(self, selector):
        require(not self.reconfigured and selector in ("namespace", "ns", None), "fresh unsampled namespace")
        options = {selector: self.ns} if selector else {}
        stages = [{STAGE: options}]
        if not selector:
            stages.append({"$match": {"ns": self.ns}})
        command = {"aggregate": 1, "pipeline": stages, "cursor": {}}
        expected = cursor([], NamespaceIn("admin"))
        if self.m.profile == "standalone":
            step = admin("sampler.list_deployment", command, fail())
        elif selector == "ns":
            step = admin("sampler.spelling", command, OneOf((expected, fail())))
            step = replace(step, review=SourceReview("sampler.ns_example", expected))
        else:
            step = admin("sampler.empty", command, expected)
        self.m.steps.append(step)


def changes(label, profile):
    require(profile in ("replica", replica.ROUTER), "one member or single config shard")
    s = Sampling(label)
    s.empty(None)
    s.empty("namespace")
    for opts in (full(5.0), full(0.5), full(50.0), OFF):
        s.configure(opts)
    return replace(s.m.finish(), profile=profile)


def histories():
    s = Sampling("standalone", "standalone")
    s.configure(full(5.0))
    s.empty(None)
    yield s.m.finish()
    s = Sampling("spelling")
    s.empty("ns")
    yield s.m.finish()
    yield changes("member", "replica")
    yield changes("routed", replica.ROUTER)
    s = Sampling("ignore")
    s.configure(full(4.0))
    s.configure({**OFF, "samplesPerSecond": 10.0})
    yield s.m.finish()
    for i, invalid in enumerate(({}, {"mode": "partial"}, {"mode": "full"}, full(-0.5), full(51.0))):
        s = Sampling("bad_" + str(i))
        s.configure(full(1.5))
        s.configure(invalid)
        s.configure(OFF)
        yield s.m.finish()
    for rename in (False, True):
        s = Sampling("rename" if rename else "drop")
        s.configure(full(5.0))
        s.reset(rename)
        s.configure(full(7.0))
        s.configure(OFF)
        yield s.m.finish()


def clients():
    p = changes("driver", replica.ROUTER)
    yield replace(simple_commands(p.name, "client.sampler", p.steps), profile=replica.ROUTER)
