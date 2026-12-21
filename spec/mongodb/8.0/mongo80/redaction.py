"""Evaluate recursive redaction with a fixed root and local current document."""

from enum import Enum

from .expressions import ExpressionFailure, MISSING, value


class Action(Enum):
    DESCEND = 1
    KEEP = 2
    PRUNE = 3


def apply(rows, expression, rules, scope):
    def redact(item, environment):
        if type(item) is list:
            return [r for v in item if (r := redact(v, environment)) is not MISSING]
        if type(item) is not dict:
            return item
        result = value(expression, item, rules, environment)
        if result is Action.PRUNE:
            rules.add("redact.prune")
            return MISSING
        if result is Action.KEEP:
            rules.add("redact.keep")
            return item
        if result is not Action.DESCEND:
            raise ExpressionFailure("redact.action")
        rules.add("redact.descend")
        return {k: r for k, v in item.items() if (r := redact(v, environment)) is not MISSING}

    actions = {a.name: a for a in Action}
    return [r for row in rows if (r := redact(row, {**scope, **actions, "ROOT": row})) is not MISSING]
