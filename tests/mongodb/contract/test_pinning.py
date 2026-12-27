from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
import loss
import published_pinning as published
import sources
import unified
import wire
from mongo80 import pin_faults, pinning as model, routed_txn
from mongo80.terms import Long, ObjectId, Unsupported, Violation, check


class PinningCases(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {row["testIndex"]: row for row in sources.rows("pinning") if row["suite"] == model.UNPIN}
        cls.plans = {k: model.compile_program(row) for k, row in cls.rows.items()}

    def test_observation_requests_do_not_reveal_the_answer(self):
        for index in model.NORMAL:
            plan, offsets = self.plans[index]
            steps = self.rows[index]["steps"]
            owners = [plan.steps[n].expect.fields["value"] for n in offsets
                      if model.RELEASE in plan.steps[n].rules]
            self.assertEqual(owners, [Long(0)] if index == 1 else [routed_txn.SERVER, Long(0)])
            self.assertNotIn("assertSession", str(steps))
            changed = deepcopy(steps)
            for s in changed:
                if s["name"] == model.SAMPLE:
                    s["name"] = "assertSessionPinned"
            with self.assertRaisesRegex(ValueError, "ownership"):
                published.audit(plan, offsets, {"operations": changed})

    def test_shared_counter_and_generated_id_survive_an_ordinary_write(self):
        plan, offsets = self.plans[5]
        bindings = {}
        ids = [ObjectId(bytes([i]) * 12) for i in (1, 2)]
        for index, pos in enumerate((1, 4)):
            call = plan.steps[offsets[pos]]
            self.assertEqual(call.request["document"], {"x": 1})
            event = call.expect.fields["events"][0]["command"]
            self.assertEqual(event.fields["txnNumber"], Long(index + 1))
            ident = event.fields["documents"][0]["_id"]
            if index:
                self.assertIn("autocommit", event.absent)
                with self.assertRaises(Violation):
                    check(ident, ids[0], bindings)
            check(ident, ids[index], bindings)
            check(call.expect.fields["reply"], {"insertedCount": 1, "insertedId": ids[index]}, bindings)
        rows = plan.steps[-1].expect.fields["rows"]
        result = [{"_id": ident, "x": 1} for ident in ids]
        check(rows, result[::-1], bindings)
        with self.assertRaises(Violation):
            check(rows, result[:1] * 2, bindings)
        aborted = self.plans[1][0].steps[-1].expect.fields["rows"]
        with self.assertRaises(Violation):
            check(aborted, result[:1], bindings)

    def test_wrong_profile_and_unannounced_action_are_rejected(self):
        plan, _ = self.plans[6]
        row = next(r for r in sources.rows("unified") if r.get("history") == plan.name)
        unified.validate_links([row], {plan.name: plan.profile}, {})
        for other in ("replica", "standalone", "router"):
            with self.assertRaisesRegex(ValueError, "invalid unified profile"):
                unified.validate_links([row], {plan.name: other}, {})
        with self.assertRaisesRegex(ValueError, "router transaction"):
            contract.validate([replace(plan, profile="router")], contract.rulebook(), "client")
        row = deepcopy(self.rows[4])
        row["steps"][4]["name"] = "commitTransaction"
        with self.assertRaises(Unsupported):
            model.compile_program(row)

    def test_error_is_confined_to_the_selected_router_and_same_transaction(self):
        fault = loss.RouterFault("insert", "close")
        identity = {"lsid": {"id": "one"}, "txnNumber": Long(1), "autocommit": False}

        def insert(port=21322, **values):
            packet = wire.frame(47, {"insert": "c", "documents": [{"x": 1}], **values}, "documents")
            return fault.next_action(port, "insert", packet)

        self.assertIsNone(insert(21323))
        self.assertIsNone(insert(startTransaction=True, **identity))
        with self.assertRaises(Violation):
            insert(21323, **identity)
        for altered in ({"txnNumber": Long(2)}, {"lsid": {"id": "other"}}, {"startTransaction": True}):
            with self.assertRaises(Violation):
                insert(**{**identity, **altered})
        self.assertEqual(insert(**identity), "close")
        self.assertIsNone(insert(**identity))
        self.assertEqual(fault.applied, ["close"])

    def test_completion_errors_are_not_equivalent_to_lost_replies(self):
        for index in model.INTERRUPTED:
            plan, offsets = deepcopy(self.plans[index])
            end = plan.steps[offsets[2]]
            result = end.expect.fields
            self.assertEqual(plan.steps[offsets[2] - 1].expect.fields["value"], routed_txn.SERVER)
            self.assertEqual(plan.steps[offsets[3]].expect.fields["value"], Long(0))
            self.assertEqual(result["routerApplied"], [end.request["routerFault"]])
            failure = result["routerEvents"][1].fields
            self.assertEqual(failure["phase"], "failed")
            self.assertEqual(failure["server"], routed_txn.SERVER)
            self.assertEqual(result["success"], index != 0)
            if not index:
                self.assertEqual(result["commitLabels"], {pin_faults.TRANSIENT: True, pin_faults.UNKNOWN: False})
            end.request["routerFault"] = "lose"
            with self.assertRaisesRegex(ValueError, "pinned transaction fault"):
                driver.observe("unused", (21232, 21233), plan)
