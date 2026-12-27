"""Client bulk replacement of a field indexed for equality."""

from dataclasses import dataclass, replace

from . import bulk_client, qe_equality as e, queryable as q
from .terms import Bag, Contains, Kind, Long, Ref, fail, require


CASE = e.Case(e.INT)
DB = "crud-tests"
COLL = "coll0"
NS = DB + "." + COLL
MESSAGE = "Only insert is supported in BulkWrite with multiple operations and Queryable Encryption"
BULK = "client.qe_bulk"
REJECT = "client.qe_bulk_multiple"
VERIFY = "client.qe_bulk_state"


def key(inputs):
    item, = CASE.keys(inputs)
    return {**item, "keyAltNames": ["local_key"]}


def schema():
    return {"type": 1, "schema": {NS: {**q.state(COLL), **CASE.fields}}}


def encrypted(slot):
    return Ref(slot, Kind.ENCRYPTED)


@dataclass(frozen=True)
class Example:
    multiple: bool

    def __post_init__(self):
        require(type(self.multiple) is bool, "bulk replacement cardinality")

    @property
    def name(self):
        return "bulk-multiple" if self.multiple else "bulk-replace"

    def rows(self, *, final=False):
        if self.multiple:
            return []
        return [{"_id": i, CASE.path: 44 if i == 1 and final else i * 11} for i in (1, 2, 3)]

    def models(self, *, explicit=False):
        for i in range(1, 3 if self.multiple else 2):
            query = encrypted("match" + str(i)) if explicit else i * 11
            changed = encrypted("replacement" + str(i)) if explicit else 44
            yield {"replaceOne": {"namespace": NS, "filter": {CASE.path: {"$eq": query}},
                                  "replacement": {CASE.path: changed}}}

    def counts(self):
        require(not self.multiple, "no result after rejected command")
        return {"insertedCount": 0, "upsertedCount": 0, "matchedCount": 1, "modifiedCount": 1, "deletedCount": 0}

    def prepare(self, master):
        yield from e.configure(master)
        yield from e.opts(CASE)
        first = True
        for row in self.rows():
            yield e.encrypt(CASE, "initial" + str(row["_id"]), row[CASE.path], first=first)
            first = False
        for i, _ in enumerate(self.models(), 1):
            yield e.encrypt(CASE, "replacement" + str(i), 44, first=first)
            first = False
        yield e.explicit("encrypt_opts_set_query_type", queryType="equality")
        for i, _ in enumerate(self.models(), 1):
            yield e.encrypt(CASE, "match" + str(i), i * 11)
        if not self.multiple:
            yield e.encrypt(CASE, "after", 44)
        yield e.explicit("encrypt_opts_destroy")
        yield e.explicit("destroy")

    def insert(self):
        docs = [{"_id": r["_id"], CASE.path: encrypted("initial" + str(r["_id"]))} for r in self.rows()]
        command = {"insert": COLL, "ordered": True, "documents": docs, "encryptionInformation": schema()}
        return q.call(BULK, "mongoc_collection_insert_many", database=DB, collection=COLL,
                      documents=docs, events=[metadata(), q.event(command, DB)],
                      result={"reply": Contains({"insertedCount": len(docs)})})

    def write(self):
        models = list(self.models(explicit=True))
        namespaces = {}
        operations = [bulk_client.translate(model, namespaces) for model in models]
        require(namespaces == {NS: 0}, "single encrypted namespace")
        cmd = {"bulkWrite": 1, "ordered": True, "errorsOnly": True, "ops": operations,
               "nsInfo": [{"ns": NS, "encryptionInformation": schema()}]}
        events = [metadata()] if self.multiple else []
        events.append(q.event(cmd, "admin"))
        call = q.call(REJECT if self.multiple else BULK, "mongoc_bulkwrite_execute", models=models, events=events)
        if self.multiple:
            # The automatic test's errorContains applies to query analysis.
            # Supplying explicit values sends the invalid options to the server.
            reply = Contains({**fail(72).fields, "codeName": "InvalidOptions"})
            exc = Contains({"topLevelError": True, "invalidArgument": False, "domain": "server",
                            "code": 72, "message": Kind.NONEMPTY, "errorReply": reply,
                            "writeErrors": {}, "writeConcernErrors": {}})
            result = Contains({"events": events, "success": False, "exception": exc}, ("result",))
        else:
            counts = {k: Long(v) for k, v in self.counts().items()}
            result = Contains({"events": events, "success": True, "result": counts}, ("exception",))
        return replace(call, expect=result)

    def check(self):
        rows = self.rows(final=True)
        if rows:
            predicate = e.expression(CASE, "after")
            cmd = {"find": COLL, "filter": predicate, "encryptionInformation": schema()}
            yield q.call(VERIFY, "mongoc_collection_find_with_opts", database=DB, collection=COLL, filter=predicate,
                         events=[q.event(cmd, DB), q.vault_metadata(), q.lookup([q.FIRST])],
                         result={"rows": [Contains(rows[0])]})
            yield q.call(VERIFY, "mongoc_collection_find_with_opts", database=DB, collection=COLL, filter={},
                         events=[q.event({"find": COLL, "filter": {}}, DB)],
                         result={"rows": Bag([Contains(r) for r in rows])})
        stored = [{"_id": r["_id"], CASE.path: Kind.ENCRYPTED, q.SAFE: [Kind.BINARY]} for r in rows]
        yield q.call(VERIFY, "mongoc_collection_find_with_opts", database=DB, collection=COLL, plain=True,
                     filter={}, events=[q.event({"find": COLL, "filter": {}}, DB)], result={"rows": Bag(stored)})

    def program(self, inputs):
        _, master, _ = q.fixtures(inputs)
        steps = [q.plain(), *q.seed([key(inputs)]), q.create(CASE.fields, coll=COLL, db=DB),
                 *q.configure(master), *self.prepare(master)]
        if not self.multiple:
            steps.append(self.insert())
        return q.finish(self.name, [*steps, self.write(), *self.check()])


def metadata():
    return q.event({"listCollections": 1, "filter": {"name": COLL}}, DB)


def histories(inputs):
    return [Example(multiple).program(inputs) for multiple in (False, True)]
