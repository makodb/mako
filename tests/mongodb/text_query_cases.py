"""The native MongoDB $text predicate, bounds, phrase matching, and text scores."""
from bson import Decimal128, Int64, Regex

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from text_indexes_cases import index

DB = "native_text_query"
OP = "$text"
SEARCH = "$search"
CASE = "$caseSensitive"
DIACRITIC = "$diacriticSensitive"
LANG = "$language"
SCORE = {"$meta": "textScore"}
SCORED = {"_id": 1, "score": SCORE}
BY_ID = {"_id": 1}
RANK = {"relevance": SCORE, "_id": 1}
TERM = {SEARCH: "blue"}
MATCH = {OP: TERM}
STRICT = {"apiVersion": "1", "apiStrict": True}


def query(terms="blue", **opts):
    return {OP: {SEARCH: terms, **opts}}


def find(name, predicate=MATCH, **kw):
    return {"find": name, "filter": predicate, **kw}


def scored(name, terms, opts=None, sort=BY_ID, **kw):
    return find(name, query(terms, **(opts or {})), projection=SCORED, sort=sort, **kw)


def seed(name, rows, opts=None):
    yield f"load-{name}", [], {"insert": name, "documents": rows}
    if opts is not None:
        yield f"index-{name}", [], index(name, **opts)


def syntax():
    invalid = [None, 1, -5, 0.5, "blue", True, False, Regex("blue"), [], [{}], {}, {"search": "blue"}]
    for key in [SEARCH, LANG, CASE, DIACRITIC, "unknown", "$unknown"]:
        for value in [None, 0, 1, Int64(1), Decimal128("2"), 1., [], {}, False, True, "", "x", "en", Regex("blue")]:
            invalid.append({**TERM, key: value})
    for values in [
        {CASE: False}, {LANG: "invalid"}, {LANG: None, SEARCH: 1},
        {SEARCH: 1, CASE: 1, LANG: 0}, {**TERM, CASE: 1, LANG: False, DIACRITIC: 1},
        {**TERM, LANG: "bad", CASE: False}, {"unknown": True, SEARCH: 0},
        {**TERM, LANG: "eng"}, {**TERM, LANG: "ENGLISH"}, {**TERM, LANG: "en-US"},
        {**TERM, LANG: "EN"}, {**TERM, LANG: "NONE"}, {**TERM, LANG: "none"},
    ]:
        invalid.append(values)
    for name in ["absent", "plain", "books"]:
        for i, value in enumerate(invalid):
            yield f"parse-{name}-{i}", find(name, {OP: value}, sort=BY_ID, projection=BY_ID), []
        for i, opts in enumerate([
            {}, {"hint": {}}, {"hint": "search"}, {"hint": {"$natural": 1}}, {"hint": {"_id": 1}},
            {"sort": {"$natural": -1}}, {"sort": BY_ID}, {"sort": RANK},
            {"projection": SCORED, "sort": BY_ID}, STRICT, {"apiVersion": "1"},
            {"returnKey": True, "sort": BY_ID}, {"showRecordId": False}, {"batchSize": 0},
            {"skip": 1, "limit": 3}, {"min": {"x": 1}}, {"max": {"_id": 3}},
            {"collation": {"locale": "simple"}},
        ]):
            yield f"controls-{name}-{i}", find(name, **opts), []


def contexts():
    other = query("sky")
    for i, predicate in enumerate([
        {"$and": [MATCH]}, {"$and": [{"tag": 1}, MATCH]}, {"$or": [MATCH]}, {"$nor": [MATCH]},
        {"$or": [MATCH, {"tag": 1}]}, {"$or": [MATCH, {"_id": 1}]}, {"$or": [{"_id": 1}, MATCH]},
        {"$or": [{"_id": 3}, MATCH]}, {"$or": [{"_id": 2}, {"$and": [{"tag": 1}, MATCH]}]},
        {"$and": [MATCH, other]}, {"$or": [MATCH, other]}, {**MATCH, "$and": [other]},
        {**MATCH, "$nor": [other]}, {"$nor": [{"$and": [MATCH]}]}, {"$nor": [{"$or": [{"_id": 0}, MATCH]}]},
        {"$and": [{"$and": [MATCH]}]}, {"$and": [{"$or": [MATCH, {"_id": 0}]}]},
        {"title": MATCH}, {"title": {"$not": MATCH}}, {"title": {"$elemMatch": MATCH}},
        {"title": {"$all": [{"$elemMatch": MATCH}]}}, {"$not": MATCH}, {"$expr": MATCH},
        {**MATCH, "p": {"$near": [1, 2]}}, {"p": {"$nearSphere": [0, 0]}, **MATCH},
        {**MATCH, "title": {"$exists": True}}, {**MATCH, "tag": 1},
        {**MATCH, "_id": 1}, {**MATCH, "_id": 3}, {**MATCH, "_id": {"$in": [0, 1, 2]}},
        {**MATCH, "$expr": {"$gt": ["$_id", 1]}}, {**MATCH, "$or": [{"tag": 1}, {"tag": 3}]},
    ]):
        for j, projection in enumerate([BY_ID, SCORED]):
            yield f"context-{i}-{j}", find("books", predicate, projection=projection, sort=BY_ID), []


def content():
    return ["blue", "BLUE", "Blue", "red", "blue!", " blue", "blue ", "blue blue", "blue blue blue",
            "blue sky", "sky blue", "blue in the sky", "blue-sky", "Blue SKY", "blue  sky", "blue, sky",
            "sky", "blue sky light", "bright blue sky", "red blue", "blue sky blue", "blue sky blue sky",
            ["blue", "blue"], ["blue", "sky"], ["blue sky", "light blue"], "bluebird", "sky bluebird",
            "blue skyward", "red tinted blue skies", "blueberry sky", "the", "and", "the blue", "blúe",
            "bLúE skies", "sky red blue blue blue", "blues", "blue.sKy", "light sky", "blue\nsky", "blue—sky",
            "black and blue", ["red", "red", "blue blue"], [], [["blue"]], {}, 10, None, "blue\x00sky",
            "blue world", "the other", "a bright blue sky with a blue bird", "sky blueish", "blue 12 red;blue"]


def books():
    return [{"_id": i, "tag": i % 3, "title": value} for i, value in enumerate(content())]


def terms():
    return ["blue", "Blue", "BLUE", "sky", "skies", "blues", "blue sky", "sky blue", "blue blue",
            "blue sky red", "sky blue light red", "sky sky SKY", "red sky", "and", "the", "", " ", " ; ",
            "unknown", "ue", "bluebird", "blue*", "*sky", "blue.", "blue-sky", "blue,sky", "blue+sky",
            "blue/sky", "blue\nsky", "blue—sky", "blue\x00sky", "12", "blue 12", "blue AND sky", "blue OR sky",
            "-blue", "-", "--", "-blue -sky", "sky -blue", "-blue sky", "blue -sky", "blue -blue",
            "blue -sky red", "blue -sky -red", "blue -sky-red", "blue -sky.red", "blue -sky,red", "blue - sky",
            "blue --sky", "blue -the", "blue -the-sky", "blue (-sky)", "blue-red -sky", "blue -skies",
            '"blue"', '"blue sky"', '"sky blue"', '"blue   sky"', '"blue, sky"', '"Blue SKY"', '"blue-sky"',
            '"blue in the sky"', '"blue in the sky" red', '"blue sky" red', 'blue "blue sky"', '"blue" "sky"',
            '"blue" "sky" "red"', '"blue sky" "red"', '"blue sky" -light', 'blue -"blue sky"',
            'blue -"sky red"', 'blue -"sky" -red', '-"blue sky"', '"blue sky" -"blue"', '"blue" -blue',
            '"the"', 'blue "the"', 'blue -"the"', 'blue "ue"', 'blue "lue s"', 'blue "lue"', 'blue "bird"',
            '"blue s"', 'blue "s"', 'sky "blueb"', 'blue ""', 'blue -""', 'blue "sky', 'blue -"sky',
            'blue "-sky"', 'blue-"sky"', '"blue""sky"', 'blue ""sky""', 'blue “sky”', "blúe", "blúe -sky"]


def matches():
    for i, term in enumerate(terms()):
        for j, sort in enumerate([BY_ID, RANK]):
            yield f"terms-{i}-{j}", scored("books", term, sort=sort), []
    for i, term in enumerate(["blue", "sky", "blue sky", "sky blue", "red blue sky", '"blue sky"', "blue -sky",
                              'red "blue sky"', "blue -red -light", "light sky red", "skies", "blue skyward"]):
        for j, extra in enumerate([{}, {"batchSize": 1, "skip": 1, "limit": 7}, {"limit": 2, "singleBatch": True}]):
            yield f"natural-{i}-{j}", find("books", query(term), projection=BY_ID, **extra), []
        for j, extra in enumerate([{"batchSize": 2}, {"skip": 1, "limit": 3}, {"batchSize": 0, "limit": 10}]):
            yield f"paged-{i}-{j}", scored("books", term, sort=RANK, **extra), []
    for i, term in enumerate(["blue", "Blue", "BLUE", "blúe", "bLúE", "blues", "sky", "skies", "BLUE sky",
                              "BLUE -sky", "blue -Sky", "blue -blúe", '"Blue SKY"', 'blue "Blúe"', 'blue -"sky"']):
        for j, opts in enumerate([{CASE: True}, {DIACRITIC: True}, {CASE: True, DIACRITIC: True}]):
            yield f"sensitive-{i}-{j}", scored("books", term, opts), []


def setup():
    yield "reset", [], {"dropDatabase": 1}
    yield from seed("plain", books()[:2])
    yield from seed("books", books(), {})


def capture(address, client):
    def cases():
        yield from syntax()
        yield from contexts()
        yield from matches()

    records = capture_commands(address, client, DB, setup())
    records += capture_pipeline(address, client, DB, [], cases())
    with client(address) as conn:
        conn.drop_database(DB)
    return records


def text_query_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
