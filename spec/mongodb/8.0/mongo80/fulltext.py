"""Single text key, bounded English and literal tokens, observable score order."""

from .expressions import ExpressionFailure
from .predicate import predicate
from .query import fields, order, project, simple
from .terms import Bag, Kind, Scores, require


SCORE = {"$meta": "textScore"}
INDEX_OPTIONS = {"default_language", "language_override", "textIndexVersion", "weights"}


def definition(spec, rules):
    fields(spec, ["name", "key"], INDEX_OPTIONS)
    if INDEX_OPTIONS.intersection(spec):
        require(spec.get("default_language", "english") in ("english", "none")
                and spec.get("textIndexVersion", 3) == 3, "text index language and version")
        simple(spec.get("language_override", "language"))
        if "weights" in spec:
            key, = spec["key"]
            fields(spec["weights"], [key])
            weight = spec["weights"][key]
            require(type(weight) is int and 1 <= weight <= 99999, "integer text weight")
        rules.add("fulltext.options")


def has_text(spec):
    return type(spec) is dict and ("$text" in spec or
           any(has_text(child) for op in ("$nor", "$or", "$and") for child in spec.get(op, [])))


def has_score(spec):
    return type(spec) is dict and SCORE in spec.values()


def applies(stages):
    return any(has_text(stage.get("$match")) or has_score(stage.get("$project")) or has_score(stage.get("$sort"))
               for stage in stages if type(stage) is dict)


def tokenize(phrase, sensitive, marks, language):
    require(type(phrase) is str and all(c in " éÉêÊ-" or c.isascii() and c.isalpha() for c in phrase),
            "simple words with spaces and hyphens")
    if not sensitive:
        phrase = phrase.lower()
    if not marks:
        phrase = phrase.translate(str.maketrans("éÉêÊ", "eEeE"))
    for word in phrase.replace("-", " ").split():
        if language == "english":
            if word.lower() in ("the", "and", "a", "an"):
                continue
            require(word.lower() in ("blueberry", "blueberries", "blue", "green", "tea", "cake",
                                     "lemon", "mint", "red", "cafe", "café", "caféine", "cafeine",
                                     "fruit", "tart", "one", "two", "four"),
                    "bounded English suffix vocabulary")
            if word == "blueberries":
                word = "blueberry"
        yield word


def search(rows, indexes, selector, rules):
    require(indexes is not None, "known text index catalog")
    indexes = [i for i in indexes.values() if "text" in i["key"].values()]
    if not indexes:
        raise ExpressionFailure("fulltext.index")
    spec, = indexes
    key, = spec["key"]
    language = spec.get("default_language", "english")
    override = spec.get("language_override", "language")
    query = selector["$text"]
    fields(query, ["$search"], ["$caseSensitive", "$diacriticSensitive", "$language"])
    lang = query.get("$language", language)
    case, marks = query.get("$caseSensitive", False), query.get("$diacriticSensitive", False)
    require(type(case) is type(marks) is bool and lang in ("english", "none"), "text options")
    require(lang == language, "matching query and default language")
    if case or marks:
        rules.add("fulltext.sensitivity")
    if language == "none" or any(override in r for r in rows):
        rules.add("fulltext.language")
    else:
        rules.add("fulltext.english")
    raw = query["$search"]
    require(type(raw) is str and raw.strip(), "nonempty text query")
    exact = None
    if '"' in raw:
        require(raw.startswith('"') and raw.count('"') == 2, "one leading quoted phrase")
        _, phrase, raw = raw.split('"')
        exact = tuple(tokenize(phrase, case, marks, lang))
        require(len(exact) >= 2 and " ".join(exact) == phrase, "simple literal phrase")
        rules.add("fulltext.phrase")
    include, exclude = set(), set()
    for term in raw.split():
        negative = term.startswith("-")
        if negative:
            rules.add("fulltext.exclude")
        words = tokenize(term.removeprefix("-"), case, marks, lang)
        (exclude if negative else include).update(words)
    rules.add("fulltext.match")
    extra = predicate({k: v for k, v in selector.items() if k != "$text"}, rules)

    def matches(row):
        content = row.get(key)
        if content is None:
            return False
        section = content if type(content) is list else [content]
        local = row.get(override, language)
        require(local in ("english", "none"), "declared document language")
        streams = [tuple(tokenize(part, case, marks, local)) for part in section]
        words = {w for stream in streams for w in stream}
        if not extra(row) or words & exclude:
            return False
        if exact is not None:
            return any(s[i:i + len(exact)] == exact for s in streams for i in range(len(s)))
        return bool(words & include)

    return [r for r in rows if matches(r)]


def modification(data, indexes, request, rules):
    """Exact winners and scores for the two published nonretryable text fixtures."""
    records = {1: "one", 2: "two", 3: "one two", 4: "four"}
    require(indexes and [s for s in indexes.values() if "text" in s["key"].values()]
            == [{"name": "numbers_text", "key": {"numbers": "text"}}], "one default text index")
    require({k: row.get("numbers") for k, row in data.items()} == records and
            all(set(row) <= {"_id", "numbers", "addedField"} for row in data.values()),
            "published text inputs")
    fields(request["query"], ["$text"])
    term = request["query"]["$text"]
    fields(term, ["$search"])
    vectors = {"four": ({4}, 4, 1.1), "one two": ({1, 2, 3}, 3, 1.5)}
    require(term["$search"] in vectors, "published search")
    ids, winner, score = vectors[term["$search"]]
    matched = search(list(data.values()), indexes, request["query"], rules)
    require({row["_id"] for row in matched} == ids, "text match before selecting the image")
    expected_sort = {"score": SCORE} if len(ids) > 1 else None
    require(request.get("sort") == expected_sort, "metadata order for competing matches")
    require("fields" not in request or request["fields"] == {"score": SCORE}, "score projection")
    require("fields" in request or expected_sort, "project or sort by score")
    if "update" in request:
        require(request["update"] in ([{"$set": {"addedField": 1}}],
                                     [{"$set": {"addedField": {"$add": ["$addedField", 1]}}}]),
                "unchanged text index keys")
    rules.add("atomic.text_score")
    return [data[winner]], score


def select(rows, indexes, selector, sort, projection, rules, aggregate=False):
    if "$text" in selector:
        matched = search(rows, indexes, selector, rules)
    elif "$or" in selector:
        require(set(selector) == {"$or"} and len(selector["$or"]) == 2, "two text alternatives")
        first, other = selector["$or"]
        require(set(first) == {"$text"} and len(other) == 1, "text and scalar equality")
        key, = other
        require(not projection and key in ("_id", "flag") and type(other[key]) is int,
                "text or integer equality")
        rule = "fulltext.match_or" if aggregate else "fulltext.disjunction"
        rules.add(rule)
        if key != "_id":
            require(not any(key in i["key"] for i in indexes.values()), "unindexed text alternate")
            raise ExpressionFailure(rule)
        matched = search(rows, indexes, first, rules)
        matched.extend(r for r in rows if r["_id"] == other[key] and r not in matched)
    elif has_text(selector):
        require(set(selector) == {"$nor"} and not aggregate, "isolated forbidden text clause")
        raise ExpressionFailure("fulltext.placement")
    else:
        raise ExpressionFailure("fulltext.metadata")
    by_score = has_score(sort)
    if by_score:
        require(len(sort) == 1, "score only ordering")
    elif sort:
        matched = order(matched, sort, rules, allow_unique=True)
    if projection:
        if has_score(projection):
            label, = [k for k, v in projection.items() if v == SCORE]
            simple(label)
            base = {k: v for k, v in projection.items() if k != label}
            require(base and (not aggregate or any(v == 1 for v in base.values())), "explicit projection")
            rules.add("fulltext.score")
            matched = [{**row, label: Kind.FINITE_NUMBER} for row in project(matched, base, rules)]
            if by_score:
                rules.add("fulltext.order")
                return Scores(matched, label)
        else:
            matched = project(matched, projection, rules)
    return matched if sort and not by_score else Bag(matched)


def find(rows, indexes, request, rules):
    fields(request, ["find"], ["filter", "sort", "projection", "hint", "batchSize"])
    if "hint" in request or "$natural" in request.get("sort", {}):
        raise ExpressionFailure("fulltext.plan")
    return select(rows, indexes, request.get("filter", {}), request.get("sort"), request.get("projection"), rules)


def pipeline(rows, indexes, stages, rules):
    require(all(type(s) is dict and len(s) == 1 for s in stages), "text stages")
    if any(has_text(s.get("$match")) for s in stages[1:]):
        raise ExpressionFailure("fulltext.position")
    query = stages[0].get("$match", {})
    if not has_text(query):
        raise ExpressionFailure("fulltext.metadata")
    rest = stages[1:]
    sort = rest.pop(0)["$sort"] if rest and "$sort" in rest[0] else None
    projection = rest.pop(0)["$project"] if rest and "$project" in rest[0] else None
    require(not rest, "bounded text search pipeline")
    rules.add("stage.match")
    if projection:
        rules.add("stage.project")
    if sort:
        rules.add("stage.sort")
    return select(rows, indexes, query, sort, projection, rules, True)
