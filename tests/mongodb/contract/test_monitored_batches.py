from copy import deepcopy
from dataclasses import replace
import unittest
from urllib.parse import parse_qs, urlparse

import contract
import driver
from examples import asserted
import sources
from mongo80 import monitored_batches as model
from mongo80.terms import Contains, Ref, Unsupported, Violation, check


def get(event, key):
    return event["calls"]["mongoc_apm_command_" + event["phase"] + "_get_" + key]


class MonitoredBatches(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.vectors = {v["suite"]: v for v in sources.rows("monitored_batches")}
        plans = contract.compile_plans("monitored-batches")
        cls.plans = dict(zip(cls.vectors, plans, strict=True))

    def test_all_applicable_monitoring_examples_have_a_named_history(self):
        rows = [r for r in sources.rows("unified") if r["suite"].startswith(model.PREFIX)
                and r["gate"] == "candidate"]
        self.assertEqual(len(rows), 33)
        self.assertTrue(all(r.get("history") for r in rows))
        for name, v in self.vectors.items():
            with self.assertRaises(Unsupported):
                model.published({**v, "expectEvents": []})
            self.assertEqual(model.published(v), self.plans[name])

    def test_ping_uses_the_database_handle(self):
        call = self.plans[model.PING].steps[-1]
        self.assertEqual(call.request["api"], "mongoc_database_command_simple")
        self.assertEqual(call.request["database"], "contract")
        first, last = call.expect.fields["callbacks"]
        self.assertEqual(get(first, "database_name"), "contract")
        check(get(last, "reply"), {"ok": 1}, {})
        with self.assertRaises(Violation):
            check(get(first, "command"), {"ping": 0}, {})

    def test_operation_correlation_survives_command_boundary(self):
        execute, = (s for s in self.plans[model.MIXED].steps if model.GROUP in s.rules)
        first, done, second, end = execute.expect.fields["callbacks"]
        self.assertEqual(get(first, "command_name"), "insert")
        self.assertEqual(get(second, "command_name"), "update")
        operation = Ref(get(first, "operation_id").name)
        for callback in done, second, end:
            self.assertEqual(get(callback, "operation_id"), operation)
        self.assertEqual(get(end, "request_id"), Ref(get(second, "request_id").name))
        self.assertNotEqual(get(first, "request_id").name, get(second, "request_id").name)
        check(get(end, "reply"), {"ok": 1, "n": 1, "nModified": 1}, {})
        with self.assertRaises(Violation):
            check(get(end, "reply"), {"ok": 1, "n": 2, "nModified": 1}, {})

    def test_acknowledgement_source_is_preserved(self):
        for key, plan in self.plans.items():
            query = parse_qs(urlparse(driver.connection_string(1234, plan, None)).query)
            if key == model.CLIENT:
                self.assertEqual(query["w"], ["0"])
                self.assertEqual(plan.steps[0].request["opts"]["writeConcern"], {"w": 1})
                self.assertNotIn("writeConcern", plan.steps[-2].request)
                with self.assertRaises(ValueError):
                    driver.connection_string(1234, replace(plan, uri_w=False), None)
            else:
                self.assertNotIn("w", query)
            if key == model.SILENT:
                create, = (s for s in plan.steps if "collectionWriteConcern" in s.request)
                self.assertEqual(create.request["collectionWriteConcern"], {"w": 0})
                self.assertIs(create.expect.fields["acknowledged"], False)

    def test_fake_reply_has_no_counts_and_the_subsequent_command_has_its_own_batch(self):
        for key in (model.CLIENT, model.SILENT):
            plan = self.plans[key]
            call, = (s for s in plan.steps if model.DISPATCH in s.rules)
            first, done = call.expect.fields["callbacks"]
            self.assertEqual(get(first, "command").fields["writeConcern"], {"w": 0})
            reply = get(done, "reply")
            check(reply, {"ok": 1}, {})
            for name in ("n", "nInserted", "nDeleted", "nModified", "nMatched", "nUpserted"):
                with self.assertRaises(Violation):
                    check(reply, {"ok": 1, name: 0}, {})
                with self.assertRaises(ValueError):
                    asserted({name: {"$$exists": False}}, Contains({}))
            read = plan.steps[-1]
            self.assertEqual(read.request["filter"], {})
            rows = read.expect.fields["rows"]
            with self.assertRaises(Violation):
                check(rows, [], {})
            if key == model.CLIENT:
                self.assertIn("result", call.expect.absent)
                self.assertEqual(rows[2], {"_id": 3, "x": 333})
                self.assertEqual(rows[3], {"_id": 4, "x": 44})
            else:
                check(rows, [{"_id": 1, "x": 11}], {})

    def test_unordered_model_rejects_order_dependent_effects(self):
        case = deepcopy(self.vectors[model.CLIENT])
        case["arguments"][0]["models"][1]["updateOne"]["filter"] = {"_id": 4}
        with self.assertRaisesRegex(Unsupported, "commute"):
            model.published(case)
