"""Wire-level tag shapes on a router whose only eligible data member is primary."""

from dataclasses import replace

from . import replica, request_metadata as metadata
from .terms import History, Number, SourceReview, fail, ok, require


SUITE = "preference-tags"
MODES = ("primary", "primaryPreferred", "secondaryPreferred", "nearest")
CONTROL = "shared.preference_control"
IGNORE = "shared.preference_extra"
REJECT = "shared.preference_shape"
WILDCARD = "shared.primary_wildcard"
ABSENT = "shared.primary_without_tags"
EMPTY = "shared.tags_nonempty"
UNFILTERED = "shared.tags_no_filter"
ELEMENT = "shared.tags_document"
ARRAY = "shared.tags_array"


def document(mode, case):
    require(mode in MODES, "mode that permits a read on a lone primary")
    options = {"mode": mode}
    if case == "extra":
        return {**options, "futureField": {"tags": ["x"], "version": 2}}, IGNORE
    if case == "wildcard":
        return {**options, "tags": [{}]}, WILDCARD if mode == "primary" else CONTROL
    if case == "empty":
        return {**options, "tags": []}, EMPTY
    if case == "specific":
        require(mode == "primary", "non-wildcard tags incompatible with primary")
        return {**options, "tags": [{"dc": "elsewhere"}]}, REJECT
    if case == "fallback":
        require(mode != "primary", "non-primary tag fallback")
        return {**options, "tags": [{"dc": "elsewhere"}, {}]}, CONTROL
    if case == "badMode":
        return {**options, "mode": mode.upper()}, REJECT
    if case == "badContainer":
        return {**options, "tags": {}}, REJECT
    require(case in ("badEntry", "badTail"), "known shape")
    entries = [1, {}] if case == "badEntry" else [{}, "extra"]
    return {**options, "tags": entries}, REJECT if mode == "primary" else ELEMENT


def trial(mode, case, command):
    db = f"pref_tags_{command}_{mode}_{case}"
    pref, rule = document(mode, case)
    if command == "find":
        request, success = metadata.reading(db)
    else:
        require(command == "count", "one read operation")
        request = {"count": metadata.COLL, "query": {"x": {"$gt": 0}}}
        success = ok(n=Number(2, True))

    def read(key, document, expect):
        return metadata.wire(db, key, {**request, "$readPreference": document}, expect)

    baseline = read(CONTROL, {"mode": mode}, success)
    final = read(rule, pref, fail() if rule in (REJECT, EMPTY, ELEMENT) else success)
    if rule == ELEMENT:
        final = replace(final, review=SourceReview(ARRAY, success))
    if rule == WILDCARD:
        final = replace(final, review=SourceReview(ABSENT, fail()))
    if rule == EMPTY:
        final = replace(final, review=SourceReview(UNFILTERED, success))
    return History(db, (metadata.seed(db), baseline, final), replica.ROUTER)


def histories():
    for mode in MODES:
        for case in ("extra", "wildcard", "empty", "specific" if mode == "primary" else "fallback",
                     "badMode", "badContainer", "badEntry", "badTail"):
            for cmd in ("find", "count"):
                yield trial(mode, case, cmd)
