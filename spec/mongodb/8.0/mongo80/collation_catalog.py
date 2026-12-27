"""MongoDB 8.0.38 collation grammar, catalog expansion and rejected DDL postconditions."""

from .catalog_declarations import Catalog, FRENCH, NAME, PRIMARY, SECOND, index
from .operator_trials import failure
from .option_pairs import monitored
from .terms import Contains, Long, ok, require, same_pattern


SUITE = "collation-catalog"
ENGLISH = {**FRENCH, "locale": "en_US", "backwards": False}
LOCALES = (
    "garbage", "", "x" * 33, "en_US@" + "x" * 36 + "=y", "root", "ROOT@collation=search",
    "en_", "en_US_", "en__", "_en", "_en_US", "__en", "en__US_POSIX", "en_Comp_US_POSIX",
    "xx_US", "en_ZZ", "en_USX", "en_USA", "zh_Blah", "zh_Blahh", "en_US_FOO", "en__FOO",
    "en__POSIX", "@collation=phonebook", "en-US", "en_US-POSIX", "en_us", "en_uS",
    "en_us_posix", "zh_HANT", "ZH_hant", "de@collation", "de@collation=phonebook;",
    "de@;collation=phonebook", "zh_TW@collation=stroke", "en_US@collation=phonebook", "en_US\0",
)
TYPES = {"locale": 3, "caseLevel": "garbage", "caseFirst": 1, "strength": "garbage",
         "numericOrdering": "garbage", "alternate": 1, "maxVariable": 1, "normalization": "garbage",
         "backwards": "garbage", "version": 3}


def en(**fields):
    return {"locale": "en_US", **fields}


def rejected():
    for i, value in enumerate(LOCALES):
        yield "locale_" + str(i), "locale_bad", {"locale": value}, 2
    for i, value in enumerate(("no", "es__TRADITIONAL", "x_test", "I-test")):
        yield "alias_" + str(i), "locale_alias", {"locale": value}, None
    for field, value in TYPES.items():
        yield "type_" + field, "locale_type", en(**{field: value}), 14
    for field in ("caseFirst", "alternate", "maxVariable"):
        yield "invalid_" + field, "locale_enum", en(**{field: "invalid"}), 2
    for label, value in (("large", Long(2 ** 31)), ("fraction", 0.5), ("negative", -1), ("six", 6)):
        yield "strength_" + label, "locale_strength", en(strength=value), 2
    for strength in (1, 2):
        for case in ("upper", "lower"):
            yield f"{case}_{strength}", "locale_pair", en(strength=strength, caseFirst=case), None
    yield "backwards", "locale_pair", en(strength=1, backwards=True), None
    yield "unknown", "locale_unknown", en(unknown="field"), None
    yield "missing", "locale_missing", {}, 40414
    yield "version", "locale_version", en(version="unknownVersion"), 161


def accepted():
    yield "defaults", en()
    yield "explicit", dict(ENGLISH)
    for level in range(1, 6):
        yield "level_" + str(level), en(strength=level)
    yield "long", en(strength=Long(1))
    yield "double", en(strength=1.0)
    for field, values in (("caseLevel", (True, False)), ("caseFirst", ("upper", "lower", "off")),
                          ("numericOrdering", (True, False)), ("alternate", ("non-ignorable", "shifted")),
                          ("maxVariable", ("space", "punct")), ("normalization", (True, False)),
                          ("backwards", (True, False)), ("version", ("57.1",))):
        for i, value in enumerate(values):
            yield field + "_" + str(i), en(**{field: value})
    for order in ("lower", "upper"):
        yield order + "_with_case", en(strength=1, caseLevel=True, caseFirst=order)
    yield "reverse_secondary", en(backwards=True, strength=2)
    yield "off_primary", en(strength=1, caseFirst="off")


def effective(mode):
    require(any(same_pattern(mode, valid) for _, valid in accepted()), "accepted US English fixture")
    result = {**ENGLISH, **mode}
    value = result["strength"]
    require(type(value) in (int, Long, float) and value in range(1, 6), "integral strength")
    result["strength"] = int(value)
    return result


def plans(side):
    for label, rule, mode, code in rejected():
        c = Catalog("icu_" + side + "_reject_" + label)
        c.add(rule, {"create": NAME, "collation": mode}, failure(code))
        c.metadata(exists=False)
        # Keep the rejected field present when a named default can
        # replace its value without changing the English catalog.
        control = en(**{k: ENGLISH[k] for k in mode if k in ENGLISH and k != "locale"})
        c.create("locale_us", collation=control)
        c.metadata(options=Contains({"collation": ENGLISH}))
        yield c.finish()
    for label, mode in accepted():
        c = Catalog("icu_" + side + "_allow_" + label)
        c.create("locale_us", collation=mode)
        mode = effective(mode)
        c.metadata(options=Contains({"collation": mode}))
        c.add("locale_index", {"createIndexes": NAME, "indexes": [SECOND]}, ok())
        c.indexes([index(spec, collation=mode) for spec in (PRIMARY, SECOND)])
        yield c.finish()


def histories(*, driver):
    for plan in plans("c" if driver else "w"):
        yield monitored(plan, "client.locale_catalog") if driver else plan
