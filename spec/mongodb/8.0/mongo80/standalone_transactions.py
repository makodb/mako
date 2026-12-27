"""A standalone accepts ordinary inserts but cannot process transaction numbers."""

from .model import Model
from .terms import Binary, Long, Step, fail


def histories():
    m = Model("standalone-transaction-numbers", "standalone_numbers")
    m.issue({"insert": m.collection, "documents": [{"_id": 0}]})
    session = {"id": Binary(bytes.fromhex("2df70d8b9a614a75a619e0cd4f0d0aa1"), 4)}
    for number, rule, fields in (
        (1, "retry.standalone", {}),
        (2, "txn.standalone", {"startTransaction": True, "autocommit": False}),
    ):
        request = {"insert": m.collection, "documents": [{"_id": number}],
                   "lsid": session, "txnNumber": Long(number), **fields, "$db": m.database}
        m.steps.append(Step(("wire.frame", "wire.body", rule), request, fail(20)))
        m.issue({"find": m.collection, "sort": {"_id": 1}})
    m.issue({"insert": m.collection, "documents": [{"_id": 3}]})
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    yield m.finish()
