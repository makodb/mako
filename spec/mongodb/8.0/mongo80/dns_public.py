"""Public deployment cases. Keep network observations separate from initial resolution."""

from dataclasses import dataclass, replace

from .client import ClientHistory
from .dns_seeds import choose, histories as construction, variants
from .terms import Bag, Contains, require


SUITE = "dns-public"


@dataclass(frozen=True)
class Deployment(ClientHistory):
    source: str = ""
    group: str = ""
    ping: bool = False
    eventual: Contains | None = None


def deployed(case, dns):
    """No ping on an error or an explicitly disabled operation."""
    if case.get("error"):
        return False, None
    ping = case.get("ping", True)
    require(type(ping) is bool and (not ping or "@" not in case["uri"]), "published DNS ping")
    expected = {"pinged": ping}
    if "hosts" in case:
        expected["hosts"] = Bag(case["hosts"])
        require(len(case["hosts"]) == case.get("numHosts", len(case["hosts"])), "eventual host count")
    elif "numHosts" in case:
        # The sole count-only assertion is for a limited mongos roster.
        expected["hosts"] = choose({"numSeeds": case["numHosts"]}, dns["records"])
    return ping, Contains(expected)


def histories(rows, zone):
    result = []
    for row in rows:
        plans = construction([row], zone)
        for plan, (name, case, dns) in zip(plans, variants(row, zone), strict=True):
            require(plan.name == name, "deployment variant")
            ping, eventual = deployed(case, dns)
            first = plan.steps[0]
            first = replace(first, rules=(*first.rules, "client.uri_dns_public"))
            result.append(Deployment("dns_public_" + name.removeprefix("dns_seed_"),
                                     (first, *plan.steps[1:]), profile=plan.profile,
                                     source=row["source"], group=row["group"], ping=ping, eventual=eventual))
    return result
