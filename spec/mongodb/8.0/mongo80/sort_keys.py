"""Lexicographic keys for paths that can traverse a shared array."""

from .bson_types import comparison_key
from .terms import Undefined, require


class ParallelArrays(ValueError):
    """Two unrelated arrays require independent choices in the same document."""


def entries(value, parts, address=(), bindings=()):
    """Emit each candidate with the array locations and offsets that produced it."""
    if type(value) is list:
        if parts and parts[0].isascii() and parts[0].isdecimal():
            name, *tail = parts
            require(name == "0" or not name.startswith("0"), "canonical sort position")
            require(not any(type(x) is dict and name in x for x in value), "unambiguous sort position")
            index = int(name) if len(name) <= 10 else len(value)
            member = value[index] if index < len(value) else None
            if not tail:
                yield comparison_key(member), bindings
            else:
                yield from entries(member, tail, (*address, index), bindings)
            return
        if not value:
            # Empty terminal arrays sort below null. An absent
            # descendant of an empty array has the missing-field key.
            yield comparison_key(None if parts else Undefined()), (*bindings, (address, None))
        for i, member in enumerate(value):
            inner = (*bindings, (address, i))
            if parts:
                doc = member if type(member) is dict else None
                yield from entries(doc, parts, (*address, i), inner)
            else:
                yield comparison_key(member), inner
        return
    if not parts:
        yield comparison_key(value), bindings
    elif type(value) is dict and parts[0] in value:
        yield from entries(value[parts[0]], parts[1:], (*address, parts[0]), bindings)
    else:
        yield comparison_key(None), bindings


def combine(left, right):
    """Bindings must agree on their common prefix. Only one side may extend it."""
    for (a, i), (b, j) in zip(left, right):
        if a != b:
            raise ParallelArrays("sort.parallel")
        if i != j:
            return None
    return left if len(left) >= len(right) else right


def precedes(candidate, current, directions):
    for a, b, d in zip(candidate, current, directions, strict=True):
        if a != b:
            return a < b if d == 1 else a > b
    return False


def row_key(row, paths, directions):
    choices = [((), ())]
    for path in paths:
        joined = []
        for key, right in entries(row, path):
            for columns, left in choices:
                bindings = combine(left, right)
                if bindings is not None:
                    joined.append(((*columns, key), bindings))
        choices = joined
    require(choices, "at least one consistent sort key")
    best = choices[0][0]
    for candidate, _ in choices[1:]:
        if precedes(candidate, best, directions):
            best = candidate
    return best


def sort(rows, paths, directions):
    ranked = [(row, row_key(row, paths, directions)) for row in rows]
    require(len({key for _, key in ranked}) == len(ranked), "ambiguous sort ties")
    for i in reversed(range(len(paths))):
        ranked.sort(key=lambda pair: pair[1][i], reverse=directions[i] < 0)
    return [row for row, _ in ranked]
