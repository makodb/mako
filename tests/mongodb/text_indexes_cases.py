"""Native $text indexes on MongoDB 8.0, separate from Atlas Search indexes."""
from bson import Decimal128, Int64

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from validate_cases import normalize as normalize_validate

DB = "native_text_indexes"
TEXT = "text"
WILD = "$**"
KEY = {"title": TEXT}
STORED = {"_fts": TEXT, "_ftsx": 1}
LANGUAGES = ["danish", "dutch", "english", "finnish", "french", "german", "hungarian", "italian", "norwegian",
             "portuguese", "romanian", "russian", "spanish", "swedish", "turkish", "none"]
SHORT = ["da", "nl", "en", "fi", "fr", "de", "hu", "it", "nb", "pt", "ro", "ru", "es", "sv", "tr"]


def index(name, key=KEY, label="search", api=None, **options):
    return {"createIndexes": name, "indexes": [{"key": key, "name": label, **options}], **(api or {})}


def definition_cases():
    for key in [
        KEY, {WILD: TEXT}, {"content.$**": TEXT}, {"_id": TEXT}, {"_id": 1, **KEY}, {"$bad": TEXT},
        {"bad..name": TEXT}, {"tag": 1, **KEY}, {**KEY, "other": -1}, {"tag": -1, **KEY, "other": 1},
        {"z": TEXT, "a": TEXT}, {**KEY, "b": 1, "c": TEXT}, {"a.b": TEXT, "a": TEXT},
        {**KEY, WILD: TEXT}, {WILD: TEXT, **KEY}, {"word": TEXT, "_fts": TEXT},
        {"_fts": TEXT}, {"_fts": 1, **KEY}, {"_ftsx": 1, **KEY}, {**KEY, "_ftsx": 1}, STORED,
        {"_fts": TEXT, "_ftsx": -1}, {"_fts": TEXT, "_ftsx": 1, "other": TEXT},
        *[{**KEY, "tag": value} for value in [True, None, {}, [], "asc", 0, 2, -4, .5, "2d", "2dsphere", "hashed"]],
        {"tag": 2, **KEY}, {"tag": .5, **KEY}, {"tag": Int64(-1), **KEY}, {"x": "hashed", **KEY},
    ]:
        yield {"key": key}
    for value in [None, "", "en", "$**", 1, True, [], {}, {"title": 0}, {"title": 1.9}, {"other": 2},
                  {WILD: 1}, {"a": 1, "title": 3, "z": 9}, {"": 1}, {"bad..path": 1}, {"x.$a": 1},
                  {"$invalid": 1}, {"$**.x": 1}, {"a.$**": 1}]:
        yield {"weights": value}
    for value in [True, -1, 0, 1, 1.5, .1, Decimal128("1.2"), Int64(7), 99999, 100000, 2**32, 2**40, "2",
                  "", {}, None, [], float("nan"), float("inf"), float("-inf")]:
        yield {"weights": {"title": value}}
        yield {"textIndexVersion": value}
    for key in ["default_language", "language_override"]:
        for value in [0, None, True, 1.5, [], {}, "", "NONE", "EN", "eng", "none", "English", "unknown",
                      "_id", "$lang", "a.b", "a..b", "x", "title"]:
            yield {key: value}
    for word in LANGUAGES + SHORT + ["no", "nn", "simple", "ar", "zh", "el", "ja", "tr", "en-US"]:
        yield {"default_language": word}
    for version in [1, 2, 3]:
        for extra in [{"key": STORED, "weights": {"title": 1}}, {"key": {WILD: TEXT}, "weights": {"a": 4}},
                      {"default_language": "EN"}, {"default_language": "invalid"}, {"default_language": "none"},
                      {"weights": {"title": 7}}, {"key": {**KEY, "tag": 1, "body": TEXT}}]:
            yield {"textIndexVersion": version, **extra}
    for opts in [{"unique": True}, {"unique": False}, {"hidden": True}, {"sparse": True}, {"sparse": False},
                 {"expireAfterSeconds": 60}, {"partialFilterExpression": {"visible": True}}, {"v": 1},
                 {"background": True}, {"prepareUnique": True}, {"collation": {"locale": "simple"}},
                 {"api": {"apiVersion": "1", "apiStrict": True}}]:
        yield opts


def catalog_cases():
    for i, opts in enumerate([
        {}, {"key": {"title": TEXT, "body": TEXT}, "weights": {"title": 10}},
        {"key": {"a": 1, "title": TEXT, "b": -1}, "weights": {"z": 2}, "default_language": "fr"},
        {"key": {WILD: TEXT}}, {"key": STORED, "weights": {"title": 1}},
        {"textIndexVersion": 1}, {"textIndexVersion": 2}, {"textIndexVersion": 3},
        {"default_language": "en"}, {"default_language": "none", "language_override": "lang"},
        {"weights": {"title": Decimal128("3.25")}}, {"weights": {"title": Int64(8)}},
        {"sparse": True}, {"unique": True}, {"hidden": True}, {"background": True},
        {"partialFilterExpression": {"published": True}},
        {"key": {"a": Int64(1), "b": TEXT, "a2": -1.0}}, {"expireAfterSeconds": 90},
        {"key": {"loc": 1, WILD: TEXT}}, {"key": {"z": TEXT, "x": TEXT, "a": TEXT}},
    ]):
        yield f"catalog_{i}", opts


def content():
    return [
        {}, {"title": 5}, {"title": None}, {"title": True}, {"title": "the"}, {"title": "a and THE of or"},
        {"title": "The quick brown fox jumped over the lazy dog"}, {"title": "coffee Coffee coffees COFFEE"},
        {"title": "run running runs"}, {"title": ["baseball", "SOCCER", "football", "soccer"]},
        {"title": {"child": "bird blue"}}, {"title": [1, "alpha", {"title": "nested"}, ["array text"]]},
        {"title": "école école école café", "language": "french"}, {"title": "árboles", "language": "es"},
        {"title": "stop a the", "language": "none"}, {"title": "hello,world!test/another x-y_2"},
        {"title": ["word", "word", "same word"]}, {"title": ""}, {"title": "\x00"},
        {"title": "test", "language": 1}, {"title": "text", "language": "abc"}, {"language": "unknown"},
        {"title": "cafés", "language": "en"}, {"title": "english", "language": None},
        {"title": "hi", "tag": [1, 2]}, {"title": "hi", "tag": [[2]]}, {"title": "hello", "tag": 1},
        {"title": "one two", "body": "one three", "item": {"title": "one", "x": "word"}},
    ]


def writes():
    for label, opts in [
        ("simple", {}), ("prefix", {"key": {"tag": 1, **KEY}}),
        ("suffix", {"key": {**KEY, "tag": -1}}), ("wild", {"key": {WILD: TEXT}}),
        ("multiple", {"key": {**KEY, "body": TEXT}, "weights": {"title": 3}}),
        ("none", {"default_language": "none"}), ("deep", {"key": {"item.title": TEXT}}),
        ("legacy", {"textIndexVersion": 2}), ("partial", {"partialFilterExpression": {"tag": 1}}),
    ]:
        name = f"content_{label}"
        yield f"create-{label}", [], index(name, **opts)
        for i, fields in enumerate(content()):
            yield f"insert-{label}-{i}", [], {"insert": name, "documents": [{"_id": i, **fields}]}
            yield f"keys-{label}-{i}", [], {"validate": name}
        yield f"replace-{label}", [], {"update": name, "updates": [
            {"q": {"_id": i}, "u": {"$set": {"title": "a different word", "tag": 1}}} for i in [0, 1, 7, 9]
        ]}
        yield f"recheck-{label}", [], {"validate": name}
        yield f"delete-{label}", [], {"delete": name, "deletes": [{"q": {"_id": {"$lt": 10}}, "limit": 0}]}
        yield f"end-{label}", [], {"validate": name}


def refresh_multikey():
    for i, flags in enumerate([{}, {"metadata": True}, {"repair": True}, {"full": True}]):
        name = f"refresh_{i}"
        rows = [{"_id": 1, "title": "red green blue", "tags": [1, 2]},
                {"_id": 2, "title": "blue blue", "tags": 2}]
        yield f"built-{i}", [
            {"insert": name, "documents": rows}, index(name),
            index(name, {"tags": 1}, label="a_tags"),
        ], {"validate": name}
        yield f"removed-{i}", [{"delete": name, "deletes": [{"q": {"_id": 1}, "limit": 1}]}], {
            "validate": name, **flags
        }
        yield f"refresh-{i}", [], {"validate": name}
        yield f"stable-{i}", [], {"validate": name}
        yield f"restored-{i}", [{"insert": name, "documents": rows[:1]}], {"validate": name}


def long_terms():
    for version in [1, 2, 3]:
        name = f"long_{version}"
        yield f"unique-{version}", [], index(name, unique=True, textIndexVersion=version)
        for n in [5, 32, 33, 223, 224, 225, 256, 512, 4096]:
            word = "z" * n
            yield f"long-{version}-{n}", [], {"insert": name, "ordered": False, "documents": [
                {"_id": n, "title": word}, {"_id": -n, "title": word},
                {"_id": n + 10000, "title": word + "a"},
            ]}
        yield f"long-keys-{version}", [], {"validate": name}


def commands():
    yield "reset", [], {"dropDatabase": 1}
    for i, opts in enumerate(definition_cases()):
        yield f"definition-{i}", [], index(f"spec_{i}", **opts)
    for name, opts in catalog_cases():
        yield f"create-{name}", [], index(name, **opts)
    for i, opts in enumerate([
        {}, {"label": "other"}, {"key": {"x": TEXT}}, {"key": {"x": TEXT}, "label": "other"},
        {"weights": {"title": 4}}, {"default_language": "es"}, {"key": {WILD: TEXT}, "label": "other"},
        {"key": {"a": 1, "body": TEXT}, "label": "more"}, {"key": STORED, "weights": {"title": 1}},
    ]):
        name = f"again_{i}"
        yield f"again-{i}", [index(name)], index(name, **opts)
    yield from writes()
    yield from refresh_multikey()
    yield from long_terms()


def listings():
    for name, _ in catalog_cases():
        for batch in [1, 2]:
            yield f"list-{name}-{batch}", {"listIndexes": name, "cursor": {"batchSize": batch}}, []
    for label in ["simple", "prefix", "suffix", "multiple", "wild", "none", "partial"]:
        name = f"content_{label}"
        for i, hint in enumerate(["search", STORED, KEY]):
            yield f"hint-{label}-{i}", {"find": name, "hint": hint, "projection": {"_id": 1}, "sort": {"_id": 1}}, []
        yield f"rows-{label}", {"find": name, "sort": {"_id": 1}}, []


def capture(address, client):
    records = capture_commands(address, client, DB, commands(), normalize=normalize_validate)
    records += capture_pipeline(address, client, DB, [], listings())
    # Later validateDBMetadata tests can inspect every database.
    with client(address) as conn:
        conn.drop_database(DB)
    return records


def text_indexes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
