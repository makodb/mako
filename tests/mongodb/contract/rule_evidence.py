"""Join scheduled rule occurrences to reconciled reference results.

A failed position with several rules withholds credit for all of them.
It never identifies which individual requirement was violated.
"""

from collections import Counter, defaultdict

from mongo80.client import PublishedCall


def require(condition, message):
    if not condition:
        raise ValueError(message)


def consume(counter, key):
    if not counter[key]:
        return False
    counter[key] -= 1
    return True


class Credits:
    def __init__(self):
        self.counts = defaultdict(Counter)
        self.passes = defaultdict(Counter)
        self.missed = {}

    def record(self, channel, profile, rules, success, site):
        self.counts[channel, profile].update(rules)
        if success:
            self.passes[channel, profile].update(rules)
        else:
            for rule in rules:
                self.missed.setdefault(rule, {}).setdefault(channel, {"profile": profile, **site})

    def server(self, tasks, report, observed):
        """Every scheduled copy has its own denominator, including setup."""
        # Extra bootstraps can repeat the same (history, step) within a
        # suite. Count each successful copy once in its original profile.
        primary = Counter((name, n) for name, n, _ in observed)
        checks = report["publishedExamples"] + report.get("publishedChecks", []) + report["sourceReviews"]
        matched = Counter((c["history"], c["step"], c["rule"]) for c in checks if c["matched"])
        witnesses = Counter()
        for plan in tasks:
            for n, step in enumerate(plan.steps, 1):
                site = {"suite": report["suite"], "history": plan.name, "step": n}
                ok = consume(primary, (plan.name, n))
                rules = step.rules
                if type(step) is PublishedCall:
                    # Split the published example from the general API result.
                    rule = step.example_rule
                    rules = tuple(r for r in rules if r != rule)
                    result = consume(matched, (plan.name, n, rule))
                    self.record("examples", plan.profile, (rule,), result, site)
                    if result:
                        witnesses[rule] += 1
                if ok:
                    witnesses.update(rules)
                self.record("steps", plan.profile, rules, ok, site)
                review = getattr(step, "review", None)
                if review:
                    result = consume(matched, (plan.name, n, review.rule))
                    self.record("probes", plan.profile, (review.rule,), result, site)
        require(not +primary and not +matched, "unscheduled rule credit")
        require(dict(witnesses) == report["passingWitnesses"], "inconsistent primary rule credits")

    def driver(self, plans, report):
        """Private driver results have a single outcome per whole program."""
        for plan in plans:
            rules = {rule for step in plan.steps for rule in step.rules}
            site = {"suite": report["suite"], "history": plan.name}
            self.record("programs", "driver-model/" + report["suite"], rules, plan.name in report["cases"], site)

    def summary(self, registry):
        scheduled, confirmed = Counter(), Counter()
        uses = {"channels": defaultdict(Counter), "profiles": defaultdict(Counter)}
        hits = {"channels": defaultdict(Counter), "profiles": defaultdict(Counter)}
        for (kind, profile), counts in self.counts.items():
            passed = self.passes[kind, profile]
            scheduled.update(counts)
            confirmed.update(passed)
            for group, key in (("channels", kind), ("profiles", profile)):
                uses[group][key].update(counts)
                hits[group][key].update(passed)
        extra = sorted(scheduled.keys() - registry.keys())
        absent = sorted(registry.keys() - scheduled.keys())
        require(not extra, f"unsourced rule credits {extra}")
        layers, gaps = defaultdict(Counter), {}
        for name, rule in sorted(registry.items()):
            expected, passed = scheduled[name], confirmed[name]
            status = ("unscheduled" if expected == 0 else "none" if passed == 0 else
                      "all" if passed == expected else "some")
            layers[rule["layer"]][status] += 1
            if passed < expected:
                gaps[name] = {"passed": passed, "planned": expected, "firstUncredited": self.missed[name]}
                for group in uses:
                    gaps[name][group] = {k: count[name] - hits[group][k][name]
                                         for k, count in sorted(uses[group].items())
                                         if count[name] > hits[group][k][name]}
        result = {"registered": len(registry), "scheduled": len(scheduled), "withCredit": len(confirmed),
                  "allSites": len(scheduled) - len(gaps), "unscheduled": absent,
                  "layers": dict(layers), "gaps": gaps}
        for group in uses:
            result[group] = {}
            for key, counts in sorted(uses[group].items()):
                passed = hits[group][key]
                result[group][key] = {"rules": len(counts), "planned": counts.total(), "passed": passed.total(),
                                      "withCredit": len(passed), "allSites": len(counts) - len(counts - passed)}
        return result
