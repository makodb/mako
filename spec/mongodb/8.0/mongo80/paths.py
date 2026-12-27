"""Field-path traversal for predicates and aggregation expressions."""

from .terms import Bag, require


class Matches(list):
    """Keep terminal values, eligible array members and missing branches separate."""

    def __init__(self):
        super().__init__()
        self.members = []
        self.missing = False

    def add(self, value, *, indexed):
        self.append(value)
        if type(value) is list and not indexed:
            self.members.extend(value)
        else:
            self.members.append(value)

    @classmethod
    def element(cls, value):
        result = cls()
        result.add(value, indexed=True)
        return result


def match_paths(root, parts):
    found = Matches()

    def descend(value, at, *, indexed=False):
        if at == len(parts):
            found.add(value, indexed=indexed)
            return
        name = parts[at]
        if type(value) is list:
            # An implicit branch visits embedded documents, including
            # those with numeric field names. An explicit index can also
            # select one member. Its terminal array stays intact.
            for i, item in enumerate(value):
                if type(item) is dict:
                    descend(item, at)
                if name == str(i):
                    descend(item, at + 1, indexed=True)
        elif type(value) is dict and name in value:
            descend(value[name], at + 1)
        else:
            found.missing = True

    descend(root, 0)
    return found


def extract(root, parts, missing, *, traverse=True):
    """An array at a nonterminal position maps over its document elements."""
    def descend(value, at):
        require(type(value) is not Bag, "downstream use of unordered arrays")
        if at == len(parts):
            return value
        if type(value) is list:
            require(traverse, "nonterminal array in a mutation path")
            items = [descend(member, at) for member in value if type(member) is dict]
            return [item for item in items if item is not missing]
        if type(value) is dict and parts[at] in value:
            return descend(value[parts[at]], at + 1)
        return missing

    return descend(root, 0)
