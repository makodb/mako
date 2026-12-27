"""Configuration transitions independent of which individual requests get sampled."""

from dataclasses import replace

from . import replica
from .client import simple_commands
from .model import Model
from .placement import cursor
from .routing import admin
from .terms import Contains, IfPresent, NamespaceIn, Number, SourceReview, fail, ok, require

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
        require(rate is None or type(rate) is float, "double rate")
        if self.m.profile == "standalone":
            rule, expected = "sampler.deployment", fail()
        elif mode == "off" and rate is not None:
            require(self.rate is not None and 0 < rate <= 50, "isolate one conflicting option")
            example = ok(oldConfiguration=active(self.rate), newConfiguration=Contains(OFF))
            step = admin("sampler.off_rate", command, fail(72))
            self.m.steps.append(replace(step, review=SourceReview("sampler.ignored", example)))
            return
        elif mode == "full" and rate is not None and (rate == 0 or rate > 50):
            rule, expected = "sampler.rate_limits", fail(72)
        elif mode not in ("off", "full") or mode == "full" and (rate is None or rate < 0):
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
                rule = "sampler.change"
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
            step = admin("sampler.spelling", command, expected)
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
    s.configure(OFF)
    yield s.m.finish()
    for i, invalid in enumerate(({}, {"mode": "partial"}, {"mode": "full"}, full(-0.5), full(51.0), full(0.0))):
        s = Sampling("bad_" + str(i))
        s.configure(full(1.5))
        s.configure(invalid)
        s.configure(OFF)
        yield s.m.finish()
    for option, value in (("readConcern", {"level": "available"}), ("writeConcern", {"w": "majority"})):
        s = Sampling("reject_" + option)
        s.configure(full(2.0))
        request = {COMMAND: s.ns, **full(1.0), option: value}
        s.m.steps.append(admin("sampler.concern", request, fail(72)))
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


def permissions():
    from .client import ClientHistory
    from .secure import Access, SHA256
    from .terms import FreshPassword

    app = Access(replica=True)
    app.bootstrap()
    s = Sampling("secure")
    db = s.m.database
    grants = {"owner": ("dbAdmin", db), "observer": ("clusterMonitor", "admin"),
              "operator": ("clusterManager", "admin"), "elsewhere": ("dbAdmin", db + "_other")}
    for name, (role, database) in grants.items():
        app.send("client.sampler_roles", "admin", {"createUser": name, "pwd": FreshPassword(),
                 "mechanisms": [SHA256], "roles": [{"db": database, "role": role}]}, ok())

    def login(name):
        role, database = grants[name]
        app.login("admin", name)
        info = {"authenticatedUsers": [{"user": name, "db": "admin"}],
                "authenticatedUserRoles": [{"role": role, "db": database}]}
        app.send("client.secure_identity", "admin", {"connectionStatus": 1}, ok(authInfo=Contains(info)))

    def configure(options):
        granted = grants[app.principal] in (("dbAdmin", db), ("clusterManager", "admin"))
        if granted:
            s.configure(options)
        reply = s.m.steps[-1].expect if granted else fail(13)
        app.send("client.sampler_access", "admin", {COMMAND: s.ns, **options}, reply, allowed=granted)

    login("owner")
    app.send("client.sampler_roles", db, {"create": s.m.collection}, s.m.steps[0].expect)
    s.empty("namespace")
    cmd = dict(s.m.steps[-1].request)
    cmd.pop("$db")
    app.send("client.sampler_list", "admin", cmd, fail(13), allowed=False)
    configure(full(4.0))
    login("observer")
    app.send("client.sampler_list", "admin", cmd, cursor([], NamespaceIn("admin")))
    configure(full(9.0))
    login("elsewhere")
    configure(full(10.0))
    login("operator")
    configure(full(1.0))
    login("owner")
    configure(OFF)
    return ClientHistory("driver-sampling-access", tuple(app.calls), replica.SECURE)
