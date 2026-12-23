"""Match predicates, whole-word replacement and aggregation return shapes."""

from dataclasses import replace

from .aggregate_cases import published, run
from .array_cases import project
from .client import Client
from .collation_cases import base, french
from .histories import read_all
from .patterns import replace_word
from .terms import Regex


def docs(*texts):
    return [{"_id": i, "s": text} for i, text in enumerate(texts, 1)]


def names():
    return docs("Carol", "Colleen", "echo", "Cararol Col Carol", "🚀éCol")


def lines():
    return docs("BLUE", "blue\nBlue", "snow\nblue\nred", "blueberry", "a\nb")


def search(pattern, **options):
    arg = {"input": "$s", "regex": pattern, **options}
    return project(first={"$regexFind": arg}, matches={"$regexFindAll": arg}, found={"$regexMatch": arg})


def selectors():
    return [Regex("^blue", "im"), {"$regex": Regex("blue$"), "$options": "i"},
            {"$regex": "a.b", "$options": "s"}, {"$regex": "b l u # part\ne", "$options": "x"},
            {"$in": [Regex("^blue", "i"), Regex("red$")]}]


def whole_words():
    return docs("blue paint", "blueberry", "blue paint with blue paintbrush", "first blue", "BluE blue")


def substitute(op="$replaceOne", pattern=Regex(r"\bblue\b")):
    return project(word={op: {"input": "$s", "find": pattern, "replacement": "navy"}})


def regex_replace(name, documents, stage):
    h = run(name, documents, [stage])
    rows = []
    for doc in documents:
        pattern = Regex(r"\bblue\b") if doc.get("choose", True) else Regex(r"\bgreen\b")
        rows.append({"_id": doc["_id"], "word": replace_word(doc["s"], pattern, "navy", set())})
    return published(h, "text.replace_pattern", rows)


def histories():
    yield run("regex_groups", names(), [search("(C(ar)*)ol"), search(Regex("(C(ar)*)ol"))])
    yield run("regex_variants", docs("métier work vocation", "line link", "🚀linelink", "", "LINE"),
              [search("tier"), search("lin(e|k)"), search("line")])
    yield run("regex_options", lines(), [
        search("^blue$"), search("^blue$", options="m"), search("^blue$", options="im"),
        search(Regex("^blue$", "im")), search("a.b"), search("a.b", options="s"),
        search("b l # omitted\nu e", options="ix")])
    dynamic = [{"_id": 1, "s": "🚀aa🚀ab", "pattern": "(🚀)(a)", "flags": ""},
               {"_id": 2, "s": "ab\nc", "pattern": "AB.C", "flags": "is"},
               {"_id": 3, "s": "ONE\ntwo", "pattern": "^two", "flags": "m"}]
    yield run("regex_dynamic", dynamic, [search("$pattern", options="$flags")])
    flags = [{"_id": 1, "s": "Blue", "flags": "i"}, {"_id": 2, "s": "red\nblue", "flags": "m"}]
    yield run("regex_external", flags, [search(Regex("^blue"), options="i")])
    yield run("regex_flag_field", flags, [search(Regex("^blue"), options="$flags")])
    m = base("regex", french(), docs("cafe", "Cafe", "café", "cafe\u0301", "cafécafe"))
    m.issue({"aggregate": m.collection, "cursor": {}, "pipeline": search("cafe")})
    m.issue({"aggregate": m.collection, "cursor": {}, "pipeline": search("café"), "collation": french()})
    read_all(m)
    yield m.finish()
    for op in ("$regexFind", "$regexFindAll", "$regexMatch"):
        yield run(op[1:] + "_conflict", docs("a"),
                  [project(result={op: {"input": "$s", "regex": Regex("a", "i"), "options": "m"}})])
    m = base("pattern_filter", docs=lines())
    for selector in selectors():
        m.issue({"find": m.collection, "sort": {"_id": 1}, "filter": {"s": selector}})
    yield m.finish()
    yield regex_replace("regex_replace", whole_words(), substitute())
    varying = {"$cond": ["$choose", Regex(r"\bblue\b"), Regex(r"\bgreen\b")]}
    words = [{"_id": 1, "s": "green blue", "choose": True}, {"_id": 2, "s": "green blue", "choose": False}]
    yield regex_replace("regex_replace_field", words, substitute(pattern=varying))
    yield run("regex_replace_all", whole_words(), [substitute("$replaceAll")])


def clients():
    c = Client("regex_cursor")
    c.insert(lines(), many=True)
    c.aggregate(search(Regex("^blue$", "im")), wrapped=True, batchSize=2)
    for selector in selectors()[:2] + selectors()[-1:]:
        c.find({"s": selector}, sort={"_id": 1})
    h = c.finish()
    yield replace(h, steps=(h.steps[0], *(replace(s, rules=(*s.rules, "client.regex")) for s in h.steps[1:])))
    c = Client("regex_groups")
    c.insert(names(), many=True)
    c.aggregate(search("(C(ar)*)ol"), batchSize=2)
    yield c.finish()
