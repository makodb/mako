"""Plain command effects for queries that would require automatic analysis."""

from dataclasses import replace

from . import qe_equality as equality, qe_explicit as x, qe_range as ranges, queryable as q
from .terms import Contains, Kind, require


REJECT = "client.qe_plain_validation"
BOUND = "client.qe_plain_bound"
STRING = "client.qe_plain_unindexed"


def plain_insert(domain):
    doc = domain.doc(0, wrong=True)
    require(not domain.bounded and type(doc[domain.path]) is int, "int32 in unbounded schema")
    event = q.event({"insert": q.COLL, "documents": [doc], "ordered": True})
    step = q.call(REJECT, "mongoc_collection_insert_one", database=q.DB, collection=q.COLL,
                  document=doc, events=[event], plain=True)
    item = Contains({"index": 0, "code": 121, "errmsg": Kind.NONEMPTY})
    reply = Contains({"insertedCount": 0, "writeErrors": [item]}, ("insertedId", "writeConcernErrors"))
    error = Contains({"domain": "server", "code": 121, "message": Kind.NONEMPTY})
    return replace(step, expect=Contains({"events": [event], "reply": reply, "error": error, "success": False}))


def bound(domain):
    wrong, = (p for case in ranges.scenarios(domain) for p in case.queries if p.wrong_type)
    args = {"filter": wrong.filter(domain), "sort": {"_id": 1}}
    event = q.event({"find": q.COLL, **args})
    return q.call(BOUND, "mongoc_collection_find_with_opts", database=q.DB, collection=q.COLL,
                  filter=args["filter"], opts={"sort": args["sort"]}, events=[event], plain=True,
                  result={"rows": []})


def unbounded(domain, inputs):
    require(not domain.bounded, "bounded options have separate typed rejection checks")
    key, master, _ = q.fixtures(inputs)
    # Test both published operations on the empty collection. Repeat the
    # plaintext find with a valid encrypted zero present in the same field.
    steps = [q.plain(), *q.seed([key]), q.create(domain.fields()), plain_insert(domain),
             replace(q.find({}, [], plain=True), rules=(REJECT,)), bound(domain),
             *q.configure(master), *x.configure(master), *x.options(domain),
             *x.write(domain, 0, initial=True), x.explicit("encrypt_opts_destroy"), x.explicit("destroy"),
             bound(domain), x.read(domain, "find", {}, [domain.doc(0)], initial=True)]
    return q.finish("control-range-" + domain.name.lower(), steps)


def unindexed(inputs):
    case = equality.Case(equality.UNINDEXED, 1)
    _, master, _ = q.fixtures(inputs)
    query = {case.path: case.original}
    steps = [q.plain(), *equality.seed(case, inputs), *q.configure(master), *equality.configure(master),
             *equality.opts(case), equality.encrypt(case, "inserted", case.original, first=True),
             equality.insert(case), equality.explicit("encrypt_opts_destroy"), equality.explicit("destroy"),
             replace(q.find(query, [], plain=True), rules=(STRING,)),
             equality.read(case, {"_id": 1}, case.after(), keys=True),
             replace(q.find({}, case.raw(inputs), plain=True), rules=(STRING,))]
    return q.finish("control-unindexed", steps)


def histories(inputs):
    return [unbounded(ranges.Domain(name), inputs) for name in ("Double", "Decimal")] + [unindexed(inputs)]
