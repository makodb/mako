"""One successful and one invalid pipeline update for each ordinary expression condition."""

from dataclasses import dataclass

from . import date_readings, find_constraints, operator_trials as trials, placement, update_constraints, writes
from .terms import Contains, Number, Step, ok, require, same_pattern


SUITE = "pipeline-constraints"
PREFIX = trials.PREFIX + "assignment_"
RULE = "write.assignment_rejection"
PRESERVED = "write.assignment_preserved"
CLIENT = "client.assignment_preserved"


@dataclass(frozen=True)
class Subject(trials.Subject):
    @property
    def name(self):
        return PREFIX + super().name.removeprefix(trials.PREFIX)


def operation(projection):
    # A persisted prefix can be detected even if the second expression
    # happens to return the same value as the successful control.
    return {"q": {"_id": 1}, "u": [{"$set": {"attempt": {"$add": ["$attempt", 1]}}},
                                  {"$set": projection}]}


def paired(plan, *, driver):
    seed, control, rejected, _ = plan.steps
    src = rejected.subject
    target = Subject(src.role, src.operator, src.condition)
    original, = seed.request["documents"]
    valid = operation(control.request["projection"])
    invalid = operation(rejected.request["projection"])
    require(original["_id"] == 1 and "attempt" not in original
            and original.keys().isdisjoint(control.request["projection"])
            and not same_pattern(valid, invalid), "fresh assignments and a distinct invalid operand")
    row = dict(original, attempt=0)
    model = trials.population(target, [row], driver=driver)
    rules = {"write.pipeline", "stage.set", "update.counts", RULE, *trials.WIRE}
    data = [row]
    for stage in valid["u"]:
        data = writes.transform(data, "$set", stage["$set"], rules, {})
    after, = data
    require(after["attempt"] == 1 and control.request["projection"].keys() <= after.keys(),
            "successful computed assignment")
    command = {"update": model.collection, "updates": [valid], "$db": model.database}
    result = ok(n=Number(1, True), nModified=Number(1, True))
    model.steps.append(Step(tuple(sorted(rules)), command, Contains(result.fields, (*result.absent, "upserted"))))

    scoped = tuple(k for k in rejected.rules if k not in (find_constraints.RULE, "query.sort"))
    require(set(scoped) - set(trials.WIRE), "operand-specific restriction")
    reply = update_constraints.item_error(rejected.expect.fields["code"])
    model.steps.append(trials.Rejection((*scoped, "limits.item", RULE), {**command, "updates": [invalid]},
                                        reply, subject=target))
    read = {"find": model.collection, "filter": {}, "sort": {"_id": 1}, "$db": model.database}
    keys = (*trials.WIRE, "wire.bson", "cursor.end", "cursor.reply", "query.sort", "find.read", PRESERVED)
    model.steps.append(Step(keys, read, placement.cursor(data, model.database + "." + model.collection)))
    return date_readings.paired(model.finish())


def cases(*, driver):
    for plan in find_constraints.cases(driver=driver):
        yield paired(plan, driver=driver)
