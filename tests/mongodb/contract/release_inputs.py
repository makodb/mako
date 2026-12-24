"""Account for typed values without consulting an endpoint or a recorded response."""

from collections import Counter

from mongo80 import bson_types, idl_inputs as forms, routed_restart
from mongo80.terms import Bind, BsonLimit, Code, fail, same_pattern
import matrix


def parsers(expr):
    if type(expr) is dict:
        if "array" in expr:
            yield from parsers(expr["array"])
        else:
            for branch in expr["variant"]:
                yield from parsers(branch)
    elif expr in forms.PARSERS:
        yield expr


def occurrences(doc, path):
    key, _, rest = path.partition(".")
    name = key.removesuffix("[]")
    if type(doc) is not dict or name not in doc:
        return
    value = doc[name]
    if not rest:
        yield value
    elif key == name:
        yield from occurrences(value, rest)
    elif type(value) is list:
        for element in value:
            yield from occurrences(element, rest)


def alternate(step, site, path, value):
    """Two source declarations cover the same argument with different BSON domains."""
    if path == "$queryOptions" and step.command == "find" and value is None:
        from mongo80 import declared_find_documents as docs
        plan = docs.history(docs.OPTIONS, driver=False)
        control, = (s for s in plan.steps if s.review)
        if (site["history"] == plan.name and site["profile"] == plan.profile and not site.get("internalHandshake")
                and same_pattern(step, control)):
            return {"rule": docs.ABSENT, "alternate": docs.STRICT}
    if (path == "$audit" and step.command == "find" and site.get("internalHandshake")
            and site["profile"] == "router" and step.on_member and "shared.scalar" in step.rules
            and type(value) is int and value == 1 and step.review
            and step.review.rule == "shared.strict_audit" and same_pattern(step.review.expect, fail(14))):
        return {"rule": "shared.scalar", "alternate": step.review.rule}
    raise ValueError(f"unreviewed success outside declaration {step.command}.{path} in {site['history']}")


class RequestAudit:
    def __init__(self, types, handles):
        self.types = types
        self.handles = handles
        self.scopes = {}
        self.totals = Counter()

    def bind(self, scope, step, site):
        """Save the input scope before introducing this step's reply bindings."""
        key = (site["history"], site["step"])
        if key in self.scopes:
            raise ValueError(f"duplicate input site {key}")
        self.scopes[key] = scope
        predicate = routed_restart.without_agreement(step.expect) if "rwatch.last" in step.rules else step.expect
        new = {h.name: h.kind for h in self.handles(predicate, allow_agreement=True) if type(h) is Bind}
        return {**scope, **new} if new else scope

    def check(self, path, variants, hits):
        counts = Counter()
        rejected = []
        disagreements = []
        any_type = all(not field.get("ignore") and not field.get("validator")
                       and isinstance(field["type"], str) and field["type"] in forms.PARSERS
                       and "any" in forms.PARSERS[field["type"]].checked for field in variants)
        typed = {}
        for step, site in hits:
            scope = self.scopes[site["history"], site["step"]]
            outcome = matrix.outcome(step.expect)
            for index, value in enumerate(occurrences(step.request, path)):
                result = max(forms.domain(v, value, self.types, scope) for v in variants)
                counts[result.name.lower()] += 1
                if (any_type and outcome == "ok" and result is forms.Form.CHECKED
                        and (type(value) in bson_types.TYPES or type(value) in (Code, BsonLimit))):
                    name = bson_types.name(value)
                    # Keep the first structural example in coverage. During
                    # validation prefer a site that passed every deployment.
                    if name not in typed or site.get("verified") and not typed[name].get("verified"):
                        typed[name] = {**site, "command": step.command, "occurrence": index}
                if result is forms.Form.UNRESOLVED:
                    raise ValueError(f"unresolved release input {step.command}.{path} in {site['history']}")
                if result is forms.Form.OUTSIDE:
                    witness = {**site, "command": step.command, "occurrence": index}
                    if outcome == "error":
                        rejected.append(witness)
                    elif outcome == "ok":
                        reason = alternate(step, site, path, value)
                        disagreements.append({**witness, **reason})
                    else:
                        raise ValueError(f"no required outcome for invalid {step.command}.{path}")
        self.totals.update(counts)
        self.totals["rejected"] += len(rejected)
        self.totals["alternate"] += len(disagreements)
        self.totals["paths"] += 1
        self.totals["pathsWithRejection"] += bool(rejected)
        result = {"values": dict(sorted(counts.items()))}
        if shapes := {name for f in variants for name in parsers(f["type"])}:
            result["parsers"] = sorted(shapes)
        callbacks = {f["validator"]["callback"] for f in variants if "callback" in f.get("validator", {})}
        if modeled := callbacks.intersection(forms.CALLBACKS):
            result["callbacks"] = sorted(modeled)
        if rejected:
            result["rejectionSites"] = rejected
        if disagreements:
            result["otherDeclaration"] = disagreements
        if any_type:
            result["bsonTypeExamples"] = dict(sorted(typed.items()))
        if rejected:
            boundary = "rejection"
        elif any_type and set(typed) == set(bson_types.CODES.values()):
            boundary = "allTypes"
        elif all(field.get("ignore") for field in variants):
            boundary = "ignored"
        elif disagreements:
            boundary = "competing"
        else:
            boundary = "open"
        result["boundary"] = boundary
        self.totals["boundary." + boundary] += 1
        return result
