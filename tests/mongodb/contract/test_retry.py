import unittest

import contract
from mongo80.retry import Retry
from mongo80.terms import Increment, Long, Ref, Unsupported, Violation, check
import run


class RetryTests(unittest.TestCase):
    def test_only_supported_writes_consume_a_transaction_number(self):
        m = Retry("domain")
        session = m.start()
        c = m.collection
        with self.assertRaises(Unsupported):
            m.repeat(session)
        for cmd in (
            {"update": c, "updates": [{"q": {}, "multi": True, "u": {"$set": {"x": 1}}}]},
            {"delete": c, "deletes": [{"q": {}, "limit": 0}]},
            {"insert": c, "documents": [{"_id": 1}], "writeConcern": {"w": 0}},
            {"insert": c, "documents": [{"_id": 1}, {"_id": 1}]},
        ):
            with self.assertRaises(Unsupported):
                m.write(session, cmd)
        self.assertFalse(m.latest)
        self.assertFalse(m.model.state.data)
        m.write(session, {"insert": c, "documents": [{"_id": 2}]})
        self.assertEqual(m.latest[session].request["txnNumber"], Long(1))

    def test_counter_bases_are_typed_and_scoped_to_the_history(self):
        delta = Increment(Ref("before"), 2)
        check(delta, Long(23), {"before": Long(21)})
        for value, env in ((Long(23), {}), (Long(23), {"before": 21}),
                           (Long(23), {"before": Long(22)}), (23, {"before": Long(21)})):
            with self.assertRaises(Violation):
                check(delta, value, env)
        for bad in (-1, True, 1.0):
            with self.assertRaises(Violation):
                check(Increment(Ref("x"), bad), Long(7), {"x": Long(6)})

    def test_three_statements_one_command_one_new_transaction_record(self):
        plan = run.selected("retry", "retry_batch_False")[-1]
        status = [s for s in plan.steps if s.command == "serverStatus"]
        fields = {"retriedCommandsCount": Long(1), "retriedStatementsCount": Long(4),
                  "transactionsCollectionWriteCount": Long(13)}
        env = {}
        check(status[0].expect, {"ok": 1, "transactions": fields}, env)
        fields.update(transactionsCollectionWriteCount=Long(14))
        check(status[1].expect, {"ok": 1, "transactions": fields}, env)
        fields.update(retriedCommandsCount=Long(2), retriedStatementsCount=Long(7))
        check(status[2].expect, {"ok": 1, "transactions": fields}, env)
        fields.update(retriedCommandsCount=Long(4))
        with self.assertRaises(Violation):
            check(status[2].expect, {"ok": 1, "transactions": fields}, env)

    def test_retry_returns_original_image_without_reapplying_the_write(self):
        m = Retry("images")
        session = m.start()
        m.write(session, {"insert": m.collection, "documents": [{"_id": 1, "v": 2}]})
        m.write(session, {"findAndModify": m.collection, "query": {"_id": 1},
                          "update": {"$inc": {"v": 3}}})
        m.repeat(session)
        original, retried = m.model.steps[-2:]
        self.assertEqual(original.request, retried.request)
        self.assertEqual(m.model.state.data[1]["v"], 5)
        self.assertEqual(retried.expect.fields["value"], {"_id": 1, "v": 2})
        with self.assertRaises(Violation):
            check(retried.expect.fields["value"], m.model.state.data[1], {})
