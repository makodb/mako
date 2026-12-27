"""Symbolic typed update values. All time observations belong to one history."""

from copy import deepcopy

from .query import simple
from .terms import Kind, Millis, require


def malformed(update):
    if type(update) is not dict or set(update) != {"$currentDate"}:
        return False
    operands = update["$currentDate"]
    require(type(operands) is dict, "current date field map")
    for value in operands.values():
        if value is True:
            continue
        if type(value) is dict and set(value) == {"$type"}:
            if value["$type"] in ("date", "timestamp"):
                continue
            if value["$type"] in ("Date", "Timestamp"):
                return True
        require(False, "unmodeled date type specification")
    return False


def compile_change(update, rules):
    require(set(update) == {"$currentDate"} and not malformed(update), "valid isolated current date")
    operands = update["$currentDate"]
    require(operands, "nonempty time update")
    targets = {}
    for key, value in operands.items():
        parts = tuple(simple(part) for part in key.split("."))
        require(len(parts) <= 2 and parts[0] != "_id" and not any(p.isdecimal() for p in parts)
                and parts[0] not in targets, "disjoint object paths")
        if len(parts) > 1:
            rules.add("date.embedded")
        timestamp = value is not True and value["$type"] == "timestamp"
        rules.add("date.timestamp" if timestamp else "date.assign")
        targets[parts[0]] = (parts, Kind.LOGICAL_TIME if timestamp else Kind.WALL_TIME)

    def apply(row, inserting=False):
        result = deepcopy(row)
        for root, (path, kind) in targets.items():
            parent = result if len(path) == 1 else result.setdefault(root, {})
            require(type(parent) is dict, "document parent")
            previous = parent.get(path[-1])
            require(previous is None or type(previous) in (str, int) or previous == Millis(0),
                    "a known change from a different type or the epoch")
            parent[path[-1]] = kind
        return result

    return apply
