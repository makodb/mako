"""Text index selection, score projection, negative placement and restart."""

from dataclasses import replace

from .atomic_client import AtomicClient
from .fulltext import SCORE
from .model import Model
from .terms import SourceReview, Step, fail


def data():
    return [{"_id": i, "body": b, "score": "old", "flag": i % 2} for i, b in enumerate([
        "green tea", "green mint tea", "Tea and cake", "blueberries", "blueberry tart",
        "cafe", "café", "caféine", "RED", ["mint", "lemon"], None, [], "tea tea tea"], 1)] + [
        {"_id": 14, "unindexed": "tea"}]


def search(raw, **options):
    return {"$text": {"$search": raw, **{"$" + key: value for key, value in options.items()}}}


def build(collection, **options):
    index = {"name": "words", "key": {"body": "text"}, **options}
    return {"createIndexes": collection, "indexes": [index]}


def prepare(name, records=None, **options):
    m = Model("text_" + name, "items", "catalog_words_" + name)
    m.issue({"insert": m.collection, "documents": data() if records is None else records})
    m.issue(build(m.collection, **options))
    return m


def read(m, query, **opts):
    return m.issue({"find": m.collection, "filter": query, "sort": {"_id": 1}, **opts})


def scores():
    return {"projection": {"_id": 1, "body": 1, "score": SCORE}, "sort": {"order": SCORE}}


def pipeline():
    opts = scores()
    return [{"$match": search("tea mint")}, {"$sort": opts["sort"]}, {"$project": opts["projection"]}]


def lifecycle(reopen=False):
    m = prepare("recovery" if reopen else "changes")
    c = m.collection
    if reopen:
        m.issue({"fsync": 1, "lock": False})
    m.issue({"find": c, "filter": search("tea"), "sort": {"_id": 1}}, reopen_before=reopen)
    m.issue({"update": c, "updates": [{"q": {"_id": 1}, "u": {"$set": {"body": "cake"}}}]})
    m.issue({"delete": c, "deletes": [{"q": {"_id": 2}, "limit": 1}]})
    m.issue({"insert": c, "documents": [{"_id": 15, "body": "tea"}]})
    read(m, search("tea"))
    m.issue({"createIndexes": c, "indexes": [{"name": "another", "key": {"unindexed": "text"}}]})
    read(m, search("cake"))
    m.issue({"dropIndexes": c, "index": "words"})
    read(m, search("tea"))
    m.issue({"find": c, "sort": {"_id": 1}})
    return m.finish()


def histories():
    m = prepare("terms")
    for terms in ("tea mint", "tea -mint -cake", "-mint", "the and", "blue", "blueberry",
                  "blueberries", '"green tea"', '"green tea" cake', "mint-lemon"):
        read(m, search(terms))
    read(m, {**search("tea"), "flag": 1})
    yield m.finish()
    m = prepare("sensitivity")
    for word, opts in (("red", {}), ("red", {"caseSensitive": True}), ("Tea", {"caseSensitive": True}),
                       ("cafe", {}), ("cafe", {"diacriticSensitive": True}),
                       ("café", {"diacriticSensitive": True, "language": "english"})):
        read(m, search(word, **opts))
    yield m.finish()
    m = prepare("language", [{"_id": 1, "body": "the blueberries"},
                             {"_id": 2, "body": "the blueberry"},
                             {"_id": 3, "body": "the blueberries", "lang": "english"}],
                default_language="none", textIndexVersion=3, language_override="lang", weights={"body": 2})
    for word in ("the", "blueberries"):
        read(m, search(word, language="none"))
    yield m.finish()
    m = prepare("scores")
    read(m, search("tea mint"), **scores())
    read(m, search("tea"), projection={"flag": 0, "score": SCORE})
    read(m, search("tea"), sort={"rank": SCORE})
    m.issue({"aggregate": m.collection, "pipeline": pipeline(), "cursor": {}})
    m.issue({"aggregate": m.collection, "pipeline": [{"$match": search("tea")}, {"$sort": {"_id": 1}}],
             "cursor": {}})
    yield m.finish()
    m = prepare("illegal")
    for other in ({"_id": 3}, {"_id": 14}, {"flag": 1}):
        read(m, {"$or": [search("tea"), other]})
    read(m, search("tea"), hint="_id_")
    read(m, search("tea"), sort={"$natural": 1})
    read(m, {"$nor": [search("tea")]})
    read(m, {}, projection=scores()["projection"])
    for stages in ([{"$match": {}}, {"$match": search("tea")}], [{"$project": scores()["projection"]}]):
        m.issue({"aggregate": m.collection, "pipeline": stages, "cursor": {}})
    read(m, search("tea"))
    yield m.finish()
    yield from aggregation_or()
    yield lifecycle()


def aggregation_or():
    # Keep the overlap and disjoint unions separate so a duplicate in
    # one cannot hide a missing member in the other.
    for key, label in ((3, "agg_or"), (14, "agg_or_disjoint")):
        m = prepare(label)
        match = {"$match": {"$or": [search("tea"), {"_id": key}]}}
        m.issue({"aggregate": m.collection, "pipeline": [match], "cursor": {}})
        m.steps[-1] = replace(m.steps[-1], review=SourceReview("fulltext.aggregation_or", fail()))
        read(m, match["$match"])
        yield m.finish()
    m = prepare("agg_or_errors")
    bad = {"$or": [search("tea"), {"flag": 1}]}
    m.issue({"aggregate": m.collection, "pipeline": [{"$match": bad}], "cursor": {}})
    expr = {"$expr": {"$or": [search("tea"), {"$eq": ["$_id", 3]}]}}
    request = {"aggregate": m.collection, "pipeline": [{"$match": expr}], "cursor": {}, "$db": m.database}
    m.steps.append(Step(("wire.frame", "wire.body", "fulltext.expression_or"), request, fail()))
    read(m, search("tea"))
    yield m.finish()


def clients():
    c = AtomicClient("word_search")
    c.insert(data(), many=True)
    c.setup(build(c.collection))
    c.find(search("tea mint"), sort={"_id": 1}, batchSize=3)
    c.find(search("tea mint"), **scores())
    c.aggregate(pipeline())
    c.find(search("blueberry"), sort={"_id": 1})
    yield c.finish()
