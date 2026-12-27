import unittest

import contract
import driver
import loss
import sources
from mongo80 import retry_batches as model
from mongo80.terms import Binary, Contains, Kind, Long, Ref, Violation, WriteNumber, check
from test_wire import response
import wire


def execute(plan):
    call, = (s for s in plan.steps if model.RULES.intersection(s.rules))
    return call


class BatchRetries(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = {(r["suite"], r["testIndex"]): model.compile_program(r)
                     for r in sources.rows("retry_batches")}

    def test_each_group_has_a_distinct_replay_pair(self):
        plan = self.plans[model.BULK, 1]
        call = execute(plan)
        fields = call.expect.fields
        self.assertEqual(call.request["writeFaults"], ["lose", "send"] * 7)
        self.assertEqual(len(fields["events"]), 14)
        self.assertEqual(len(fields["lostWriteReplies"]), 7)
        self.assertEqual(fields["reply"].fields["upserted"], [Contains({"index": 3, "_id": 4})])
        session = Binary(bytes.fromhex("11223344556647778899aabbccddeeff"), 4)
        bindings = {}
        for i, event in enumerate(fields["events"]):
            cmd = event["command"]
            number = Long(7 + i // 2)
            doc = {**cmd.fields, "lsid": {"id": session}, "txnNumber": number}
            if i:
                with self.assertRaises(Violation):
                    check(cmd, {**doc, "txnNumber": Long(number - 1)}, bindings)
            check(cmd, doc, bindings)

    def test_numbering_applies_only_to_the_selected_session(self):
        spec = WriteNumber(Ref("selected"), ((Ref("a"), Ref("n")), (Ref("b"), Ref("m"))))
        table = {"a": 1, "b": 2, "n": Long(10), "m": Long(15)}
        for session, number in ((1, 11), (2, 16), (3, 1)):
            check(spec, Long(number), {**table, "selected": session})
        for bad in (Long(12), Long(16), 11, Long(0)):
            with self.assertRaises(Violation):
                check(spec, bad, {**table, "selected": 1})

    def test_ordered_stop_and_partial_results(self):
        for i in range(3):
            plan = self.plans[model.BULK, 5 + i]
            call = execute(plan)
            self.assertEqual(call.request["writeFaults"], ["send"] * i + ["close"] * 2)
            self.assertEqual(len(call.expect.fields["events"]), i + 2)
            reply = call.expect.fields["reply"].fields
            self.assertEqual(reply["nInserted"], int(i > 0))
            self.assertEqual(reply["nModified"], int(i > 1))
            rows = plan.steps[-1].expect.fields["rows"]
            self.assertEqual(rows[0]["x"], 12 if i == 2 else 11)
            self.assertEqual(len(rows), 1 + int(i > 0))

    def test_multi_does_not_consume_a_fault(self):
        for index in (8, 9):
            plan = self.plans[model.BULK, index]
            call = execute(plan)
            first, insert, retry = call.expect.fields["events"]
            self.assertIn("txnNumber", first["command"].absent)
            self.assertIs(insert["command"].fields["txnNumber"].kind, Kind.TXN_NUMBER)
            self.assertIsInstance(retry["command"].fields["txnNumber"], Ref)
            _, script = driver.attempt_position(plan)
            self.assertIsNone(script.next_action("insert"))
            self.assertEqual(script.next_action(first["name"]), "send")
            self.assertEqual(script.next_action("insert"), "close")
            self.assertEqual(script.next_action("insert"), "send")

    def test_one_labeled_ack_preserves_the_receipt(self):
        call = execute(self.plans[model.CONCERN, 0])
        patch = call.request["writeFaults"][0]["append"]
        raw = {"ok": 1.0, "n": 1, "metadata": Long(44)}
        modified, original = loss.add_fields(response(raw), 71, patch)
        check(call.expect.fields["lostWriteReplies"][0], original, {})
        check({**raw, **patch}, wire.reply(modified, 71), {})
        self.assertEqual(original, raw)
        with self.assertRaises(Violation):
            loss.add_fields(modified, 71, patch)

    def test_labels_and_unsafe_scripts(self):
        call = execute(self.plans[model.NONE, 0])
        issue = call.expect.fields["reply"]
        for labels in ([model.LABEL], [model.NOT_SENT], []):
            with self.assertRaises(Violation):
                check(issue, {"errorLabels": labels}, {})
        for action in ({"append": {"ok": 0}}, {"error": {"ok": 1, "code": 91}}, {"arbitrary": True}):
            with self.assertRaises(ValueError):
                loss.Attempts([], ["insert"], [action])
        self.assertTrue(any(p.name == self.plans[model.NONE, 0].name for p in contract.published_retry_cases()))
