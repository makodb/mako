"""Index removal, list options and live continuations in libmongoc 2.6.1."""

from dataclasses import dataclass

from . import estimated
from .catalog_client import CatalogClient, index_name
from .client import Call, ClientHistory, ComparedCall, event
from .terms import Contains, Kind, Long, require


API = "mongoc_collection_find_indexes_with_opts"
DROP = "client.index_selector"
REFUSE = "client.index_refusal"
OPTIONS = "client.index_arguments"
PAGES = "client.index_continuation"


def build(c, concern):
    models = [{"keys": {key: 1}} for key in ("x", "y")]
    specs = [{"key": row["keys"], "name": index_name(row["keys"])} for row in models]
    cmd = {"createIndexes": c.collection, "indexes": specs}
    reply = c.catalog.transition(cmd, "contract", c.collection, c.data, set())
    require("numIndexesAfter" in reply.fields, "two usable ordinary indexes")
    opts = {"writeConcern": {"w": 1}} if concern else {}
    args = {"models": models, "opts": opts}
    c.call("create_indexes_with_opts", args, ("client.index_create", OPTIONS), [{**cmd, **opts}],
           absent=("rawData",), reply=reply)


def listing(c, opts):
    cmd = {"listIndexes": c.collection, "cursor": {}}
    response = c.catalog.transition(cmd, "contract", c.collection, c.data, set())
    batch = response.fields["cursor"].fields["firstBatch"]
    if "comment" in opts:
        cmd["comment"] = opts["comment"]
    c.call("find_indexes_with_opts", {"opts": opts}, ("client.index_list", OPTIONS), [cmd],
           absent=("rawData", "batchSize"), rows=batch)


def histories():
    for with_opts in (False, True):
        for wildcard in (False, True):
            name = "index_" + ("opts_" if with_opts else "plain_") + ("wildcard" if wildcard else "named")
            c = CatalogClient(name)
            c.insert([{"_id": 1, "x": 6, "y": 9}])
            c.catalog.exists = True
            build(c, with_opts)
            listing(c, {"batchSize": 1, "comment": {"check": "before"}})
            index = "*" if wildcard else "x_1"
            cmd = {"dropIndexes": c.collection, "index": index}
            c.catalog.transition(cmd, "contract", c.collection, c.data, set())
            opts = {"comment": "remove"} if with_opts else {}
            api = "drop_index_with_opts" if with_opts else "drop_index"
            args = {"index": index, "opts": opts} if with_opts else {"index": index}
            absent = ("rawData",) if with_opts else ("rawData", "comment")
            c.call(api, args, (DROP, OPTIONS), [{**cmd, **opts}], absent=absent)
            if wildcard:
                refusal = Contains({"success": False, "events": [], "error": Contains({"message": Kind.NONEMPTY})})
                c.calls[-1] = ComparedCall.alongside(c.calls[-1], REFUSE, refusal)
            listing(c, {})
            c.find({"_id": 1})
            yield c.finish()


@dataclass(frozen=True)
class Case:
    """Return one index per reply so the C helper must issue two getMores."""
    comment: bool
    batch: bool

    def __post_init__(self):
        require(type(self.comment) is bool and type(self.batch) is bool, "index paging choices")

    @property
    def name(self):
        return "peer_indexes_" + ("comment" if self.comment else "plain") + ("_batch" if self.batch else "")

    @property
    def rules(self):
        return (PAGES,)

    def hello(self):
        return estimated.Case(False).hello()

    def compile(self):
        target = "list_pages"
        ident = Long(917)
        note = {"comment": {"index": "pages"}} if self.comment else {}
        opts = {**note, **({"batchSize": 1} if self.batch else {})}
        always = ("rawData", "lsid", "txnNumber") + (() if self.comment else ("comment",))
        first = event({"listIndexes": target, "cursor": {}, **note}, (*always, "batchSize"))
        more = {"getMore": ident, "collection": target, **note}
        if self.batch:
            more["batchSize"] = Long(1)
        next_event = event(more, always if self.batch else (*always, "batchSize"))
        rows = [{"v": 2, "key": {k: 1}, "name": name} for k, name in
                (("_id", "_id_"), ("x", "x_1"), ("y", "y_1"))]
        expected = Contains({"success": True, "events": [first, next_event, next_event], "rows": rows}, ("error",))
        req = {"api": API, "collection": target, "opts": opts}
        call = Call(self.rules, "listIndexes", req, expected)
        replies = tuple({"ok": 1.0, "cursor": {
            "id": ident if i < 2 else Long(0), "ns": "contract." + target,
            ("nextBatch" if i else "firstBatch"): [row],
        }} for i, row in enumerate(rows))
        return ClientHistory(self.name, (call,)), replies


CASES = tuple(Case(comment, batch) for comment in (False, True) for batch in (False, True))
