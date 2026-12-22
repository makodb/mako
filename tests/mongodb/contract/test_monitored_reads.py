from copy import deepcopy
import unittest

import contract
import sources
from mongo80 import monitored_reads
from mongo80.terms import Bind, Kind, Long, Ref, Unsupported, Violation, check


class PublishedReadTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.compile_plans("monitored-reads")
        cls.inputs = sources.rows("monitored_reads")

    def test_named_cases_have_only_operation_arguments(self):
        self.assertEqual(len(self.plans), 6)
        for vector, plan in zip(self.inputs, self.plans, strict=True):
            rows = [r for r in sources.rows("unified")
                    if r.get("history") == plan.name and r["gate"] == "candidate"]
            paths = {"command_monitoring/unified/", "command-logging-and-monitoring/monitoring/"}
            self.assertEqual({r["suite"] for r in rows}, {p + vector["suite"] + ".json" for p in paths})
            self.assertEqual([r["testIndex"] for r in rows], [vector["testIndex"]] * 2)
            changed = deepcopy(vector)
            changed["operations"][0]["expectEvents"] = []
            with self.assertRaises(Unsupported):
                monitored_reads.published(changed)

    def test_no_internal_order_or_hint_is_sent(self):
        options = self.plans[1].steps[-2]
        self.assertEqual(options.request["opts"]["sort"], {"x": -1})
        self.assertEqual(options.request["opts"]["maxTimeMS"], 6000)
        self.assertEqual(options.expect.fields["rows"], [{"x": 33}, {"x": 22}])
        ambiguous = deepcopy(self.inputs[1])
        ambiguous["documents"][2]["x"] = ambiguous["documents"][1]["x"]
        with self.assertRaisesRegex(Unsupported, "ambiguous"):
            monitored_reads.published(ambiguous)
        keys = self.plans[2].steps[-2]
        self.assertNotIn("hint", keys.request["opts"])
        self.assertNotIn("hint", keys.expect.fields["events"][0]["command"].fields)
        self.assertEqual(keys.expect.fields["rows"], [{"_id": i} for i in range(1, 6)])

    def test_cursor_operation_and_opaque_handle_span_both_commands(self):
        call = self.plans[3].steps[-2]
        callbacks = call.expect.fields["callbacks"]
        self.assertEqual([c["phase"] for c in callbacks], ["started", "succeeded"] * 2)
        events = call.expect.fields["events"]
        self.assertEqual([e["name"] for e in events], ["find", "getMore"])
        getter = "mongoc_apm_command_started_get_operation_id"
        initial = callbacks[0]["calls"][getter]
        self.assertEqual(callbacks[2]["calls"][getter], Ref(initial.name))
        results = [e["calls"]["mongoc_apm_command_succeeded_get_reply"].fields["cursor"].fields
                   for e in callbacks[1::2]]
        self.assertEqual(results[0]["id"], Bind("cursor", Kind.LIVE_CURSOR))
        self.assertEqual(results[1]["id"], Long(0))
        self.assertEqual(results[0]["firstBatch"] + results[1]["nextBatch"], call.expect.fields["rows"])
        bound = events[1]["command"].fields["getMore"]
        with self.assertRaises(Violation):
            check(bound, Long(44), {"cursor": Long(45)})

    def test_cursor_error_code_and_generated_identity_cannot_drift(self):
        plan = self.plans[-1]
        generated, malformed, read = plan.steps[-4:-1]
        self.assertNotIn("_id", generated.request["document"])
        self.assertEqual(read.expect.fields["rows"][0]["_id"], Ref("generated"))
        self.assertEqual(malformed.expect.fields["callbacks"][1]["phase"], "failed")
        self.assertFalse(malformed.expect.fields["success"])
        self.assertEqual(malformed.expect.fields["rows"], [])
        code = malformed.expect.fields["error"].fields["code"]
        check(code, 2, {"filterError": Long(2)})
        with self.assertRaises(Violation):
            check(code, 2, {"filterError": 3})
