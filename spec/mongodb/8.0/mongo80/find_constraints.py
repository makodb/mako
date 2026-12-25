"""Apply the expression operand tests to find's projection grammar on their own fixtures."""

from dataclasses import dataclass, replace

from . import date_readings, expression_constraints, expression_domains, operator_trials as trials
from .terms import require, same_pattern


SUITE = "find-constraints"
PREFIX = trials.PREFIX + "find_"
RULE = "find.expression_rejection"
CLIENT = "client.find_rejection"
PIPELINE = ("aggregate.read", "stage.sort", "stage.computed")


@dataclass(frozen=True)
class Subject(trials.Subject):
    """Keep conditions distinct from their aggregation counterparts."""

    @property
    def name(self):
        return PREFIX + super().name.removeprefix(trials.PREFIX)


def fields(name, command, invalid):
    sort, project = command["pipeline"]
    require(sort == {"$sort": {"_id": 1}} and list(project) == ["$project"], "projected operand test")
    projection = project["$project"]
    if name == "$slice":
        return {"result": {"$let": {"vars": {}, "in": projection["result"]}}}
    if name == "$toHashedIndexKey":
        # Retain the bad expression sibling, using an operand with a known key.
        expr = projection["computed"]
        if invalid:
            require(projection["pair"]["extra"] == 1, "sibling in expression document")
            expr = {**expr, "extra": 1}
        return {"result": expr}
    return projection


def paired(plan, *, driver):
    seed, control, rejected, _ = plan.steps
    src = rejected.subject
    target = Subject(src.role, src.operator, src.condition)
    model = trials.population(target, seed.request["documents"], driver=driver)
    request = {"find": model.collection, "filter": {}, "sort": {"_id": 1}}
    valid = fields(src.operator, control.request, False)
    bad = fields(src.operator, rejected.request, True)
    require(not same_pattern(valid, bad), "distinct find projections")
    model.issue({**request, "projection": valid})
    require("find.read" in model.steps[-1].rules, "projected control must succeed")
    scoped = tuple(r for r in rejected.rules if r not in PIPELINE)
    require(set(scoped) - set(trials.WIRE), "retain the operand restriction")
    command = {**request, "projection": bad, "$db": model.database}
    model.steps.append(replace(rejected, rules=(*scoped, RULE), request=command, subject=target, review=None))
    model.issue(request)
    return date_readings.paired(model.finish())


def cases(*, driver):
    for module in (expression_constraints, expression_domains):
        for plan in module.cases(driver=driver):
            target = plan.steps[-2].subject
            require(target.role == "expression", "expression constraint")
            if target.operator not in ("$meta", "$sampleRate"):
                yield paired(plan, driver=driver)
