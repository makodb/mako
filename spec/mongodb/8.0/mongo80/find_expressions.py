"""One computed find projection for each ordinary expression in the paired controls."""

from dataclasses import replace

from . import expression_constraints, expression_domains, project_paths
from .client import Client
from .model import Model
from .terms import require


PREFIX = "computed_expr_"
RULE = "find.expression"
CLIENT = "client.find_expression"


def examples():
    """Take the first declared positive input for each operator, before any execution."""
    selected = {}
    for module in (expression_constraints, expression_domains):
        for plan in module.cases(driver=False):
            seed, control, rejected, *_ = plan.steps
            if len(plan.steps) != 4:
                # Indexed metadata belongs to the projection metadata contract.
                require(plan.steps[-2].subject.operator == "$meta", "indexed expression fixture")
                continue
            target = rejected.subject
            op = target.operator
            require(target.role == "expression", "expression constraint")
            if op in ("$meta", "$sampleRate") or op in selected:
                continue
            order, stage = control.request["pipeline"]
            require(order == {"$sort": {"_id": 1}} and list(stage) == ["$project"], "projection input")
            fields = stage["$project"]
            if op == "$slice":
                # A top-level $slice on find has projection syntax. Keep
                # the array expression inside an expression-only position.
                fields = {"result": {"$let": {"vars": {}, "in": fields["result"]}}}
            elif op == "$toHashedIndexKey":
                # Use only the computed key with a published expected value.
                fields = {"result": fields["computed"]}
            selected[op] = seed.request["documents"], fields
    require(set(selected) == project_paths.COMPUTED | {"$slice"}, "one positive projection per expression")
    yield from sorted(selected.items())


def histories():
    for symbol, (rows, fields) in examples():
        title = PREFIX + symbol[1:]
        m = Model(title, title)
        m.issue({"insert": title, "documents": rows})
        m.issue({"find": title, "filter": {}, "sort": {"_id": 1}, "projection": fields})
        query = m.steps[-1]
        require("project.value" in query.rules and "find.read" in query.rules, "computed find result")
        m.steps[-1] = replace(query, rules=(*query.rules, RULE))
        m.issue({"find": title, "sort": {"_id": 1}})
        yield m.finish()


def clients():
    for symbol, (rows, fields) in examples():
        c = Client(PREFIX + symbol[1:])
        c.insert(rows, many=True)
        c.find({}, sort={"_id": 1}, projection=fields)
        call = c.calls[-1]
        c.calls[-1] = replace(call, rules=(*call.rules, CLIENT))
        c.find({}, sort={"_id": 1})
        yield c.finish()
