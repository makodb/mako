"""Source-bounded ICU examples. Only compare words in the specified finite domains."""

from .terms import require, same_pattern


DICTIONARY = {"locale": "de"}
PHONEBOOK = {"locale": "de@collation=phonebook"}
GERMAN = (DICTIONARY, PHONEBOOK)
CASE = tuple({"locale": "en_US", "strength": strength, "caseLevel": level, "caseFirst": first}
             for strength in (1, 2, 3) for level in (False, True) for first in ("off", "upper", "lower")
             if strength == 3 or level or first == "off")
VARIABLE = tuple({"locale": "en_US", "strength": strength, "alternate": alternate, "maxVariable": category}
                 for strength in (1, 3, 4, 5) for alternate in ("non-ignorable", "shifted")
                 for category in ("punct", "space"))
BACKWARDS = tuple({"locale": "en_US", "strength": 2, "backwards": flag} for flag in (False, True))
NORMAL = ({"locale": "en_US", "strength": 3, "normalization": True},)
PROFILES = {"case": CASE, "variable": VARIABLE, "backwards": BACKWARDS,
            "canonical": NORMAL, "german": GERMAN}


def enabled(mode):
    return mode and (mode.get("locale") in ("de", "de@collation=phonebook")
                     or not mode.keys().isdisjoint(("caseFirst", "alternate", "backwards", "normalization")))


def profile(mode):
    require(type(mode) is dict, "collation document")
    for name, patterns in PROFILES.items():
        if any(mode.keys() == p.keys() and all(same_pattern(mode[k], p[k]) for k in p) for p in patterns):
            return name
    require(False, "unsupported combination of collation options")


def key(word, mode, family):
    require(type(word) is str, "scalar strings only")
    if family == "german":
        require(word in ("of", "öf"), "German dictionary/phonebook pair")
        return word.replace("ö", "oe" if mode == PHONEBOOK else "o"), word == "öf"
    if family == "variable":
        require(word in ("ab", "a-b", "a b"), "space or hyphen")
        if mode["alternate"] == "shifted" and mode["strength"] < 4:
            word = word.replace(" ", "")
            if mode["maxVariable"] == "punct":
                word = word.replace("-", "")
        return word
    if family == "backwards":
        require(word in ("aa", "aá", "áa", "áá"), "two lower-case letters with optional acute accents")
        return word[::-1] if mode["backwards"] else word
    if family == "canonical":
        word = word.replace("a\u0301", "á").replace("A\u0301", "Á")
    require(family in ("case", "canonical") and word in ("a", "A", "á", "Á"), "single a with optional acute")
    accent = mode["strength"] >= 2 and word in ("á", "Á")
    case = mode["strength"] >= 3 or mode.get("caseLevel", False)
    return accent, case and word.isupper() != (mode.get("caseFirst") == "upper")


def comparison(mode, rules):
    family = profile(mode)
    rules.add("collation." + family + "_order")
    return lambda word: key(word, mode, family)


def matcher(selector, mode, rules):
    require(type(selector) is dict and len(selector) == 1, "one scalar operand")
    field, arg = next(iter(selector.items()))
    require(type(field) is str and field and "." not in field and not field.startswith("$"), "direct field")
    less = type(arg) is dict and set(arg) == {"$lt"}
    rank = comparison(mode, rules)
    target = rank(arg["$lt"] if less else arg)
    rules.add("collation.locale_filter")

    def match(row):
        actual = rank(row.get(field))
        return actual < target if less else actual == target
    return match
