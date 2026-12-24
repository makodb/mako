"""Ordinary dotted writes and numeric key ambiguity in a single-field index."""

from copy import deepcopy

from .terms import require


class PathNotViable(ValueError):
    """A modifier would have to create a field below a scalar or an unaddressed array."""


def offset(component):
    if not (component.isascii() and component.isdecimal()):
        return None
    if component != "0" and component.startswith("0"):
        return None
    # No BSON document can contain an array with 10**10 elements.
    return int(component) if len(component) <= 10 else 10**10


def ambiguous(row, path):
    """Check whether an array offset and a document field both address a prefix."""
    names = path.split(".")
    if not any(offset(name) is not None for name in names[1:]):
        return False

    def visit(value, at):
        if at == len(names):
            return False
        name = names[at]
        if type(value) is dict:
            return name in value and visit(value[name], at + 1)
        if type(value) is not list:
            return False
        index = offset(name)
        if index is not None and index < len(value):
            if any(type(doc) is dict and name in doc for doc in value):
                return True
            return visit(value[index], at + 1)
        return any(visit(doc, at) for doc in value if type(doc) is dict)

    return visit(row, 0)


def modify(row, names, arg, remove, rules):
    """Modify exactly one address. Only an existing array consumes an array index."""
    result = deepcopy(row)
    parent = result
    for i, name in enumerate(names):
        last = i == len(names) - 1
        if type(parent) is dict:
            if last:
                if remove:
                    parent.pop(name, None)
                else:
                    parent[name] = arg
                return result
            if name not in parent:
                if remove:
                    return result
                parent[name] = {}
            parent = parent[name]
            continue
        if type(parent) is list:
            index = offset(name)
            if index is None:
                require(not (name.isascii() and name.isdecimal()), "canonical update index")
                if remove:
                    return result
                raise PathNotViable
            rules.add("path.clear" if remove else "path.position")
            if index >= len(parent):
                if remove:
                    return result
                require(index - len(parent) <= 1024, "bounded update padding")
                rules.add("path.pad")
                parent.extend([None] * (index - len(parent)))
                parent.append(None if last else {})
            if last:
                if remove and parent[index] is None:
                    rules.add("path.already_null")
                parent[index] = None if remove else arg
                return result
            parent = parent[index]
            continue
        if remove:
            return result
        raise PathNotViable
    raise AssertionError("a nonempty path must terminate")
