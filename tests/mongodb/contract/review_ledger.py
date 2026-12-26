"""Account for every source question from the initial published specification."""

from collections import Counter
import json

import sources

DECISIONS = {"release", "driver", "requirement", "correction", "profile", "interpretation", "guarantee"}


def audit(rules, ledger=None):
    if ledger is None:
        ledger = json.loads((sources.SPEC / "reviews.json").read_bytes())
    initial = ledger["mandatoryReview"] + ledger["sourceReview"]
    if (len(initial) != 117 or len(set(initial)) != len(initial) or set(initial) - rules.keys()
            or ledger["baseline"] != "44b526e77"):
        raise ValueError("missing or repeated original source question")
    outstanding = {k for k, r in rules.items() if "sourceReview" in r or "mandatoryReview" in r}
    decisions = ledger["decisions"]
    if set(initial) - outstanding != decisions.keys():
        raise ValueError("every closed question needs exactly one decision")
    supplemental = ledger.get("supplemental", {})
    if (set(supplemental).intersection(initial) or set(supplemental) - rules.keys()
            or any("publishedAgainst" not in rules[key] for key in supplemental)):
        raise ValueError("supplemental decisions must identify new published comparisons")
    # A decision to keep a failed primary predicate cannot substitute for
    # a decision about a competing prediction, nor count as a passing site.
    retained = ledger.get("retained", {})
    for key, decision in retained.items():
        if (key not in rules or key in initial or key in supplemental or key in outstanding
                or "publishedAgainst" in rules[key]
                or set(decision) != {"audit", "checks", "kind", "suite", "witness", "reason", "related"}
                or decision["kind"] not in ("driver", "profile", "requirement")
                or not all(type(decision[k]) is str and decision[k].strip()
                           for k in ("suite", "audit", "witness", "reason"))
                or decision["witness"] != rules[key].get("witness")
                or type(decision["checks"]) is not int or decision["checks"] <= 0):
            raise ValueError(f"invalid retained primary decision for {key}")
    resolved = {**decisions, **supplemental}
    for key, decision in {**resolved, **retained}.items():
        links = decision.get("related", [])
        if (decision.get("kind") not in DECISIONS or not decision.get("reason", "").strip()
                or set(links) - rules.keys() or key in links or len(links) != len(set(links))):
            raise ValueError(f"invalid source decision for {key}")
        if decision["kind"] == "release" and not any(ref.startswith("release/")
                for k in (key, *links) for ref in rules[k]["evidence"]):
            raise ValueError(f"no release authority for {key}")
    for key, rule in rules.items():
        if "publishedAgainst" in rule:
            anchor = rule["publishedAgainst"]
            linked = (anchor in resolved.get(key, {}).get("related", [])
                      or key in resolved.get(anchor, {}).get("related", []))
            if (not linked or anchor not in rules or anchor in outstanding or "publishedAgainst" in rules[anchor]
                    or rule["layer"] not in ("client", "server") or rules[anchor]["layer"] != rule["layer"]
                    or rule.get("witness") != rules[anchor].get("witness")
                    or rule.get("witness") not in (None, "server-faults", "driver-helpers")
                    or not set(rule["commands"]) <= set(rules[anchor]["commands"])):
                raise ValueError(f"unbound published comparison {key}")
    return {"opened": len(initial), "remaining": sorted(set(initial) & outstanding),
            "additional": sorted(outstanding - set(initial)), "decisions": decisions,
            "byKind": dict(Counter(row["kind"] for row in decisions.values())),
            "supplemental": supplemental, "retained": retained}


def split(observations, rules):
    reviews, published = [], []
    for entry in observations:
        key = entry["rule"]
        anchor = rules[key].get("publishedAgainst")
        if anchor:
            published.append({**entry, "against": anchor})
        elif "sourceReview" in rules[key]:
            reviews.append(entry)
        else:
            raise ValueError("unregistered comparison result")
    return reviews, published
