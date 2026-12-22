from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
import loss
import published_overload as published
import sources
from mongo80 import overload as model
from mongo80.terms import Long, Unsupported, Violation, check


class Overload(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = {(r["suite"], r["testIndex"]): r for r in sources.rows("overload")}
        cls.plans = {k: model.compile_program(r) for k, r in cls.inputs.items()}

    def test_eligibility_and_limits(self):
        for key, plan in self.plans.items():
            if key[0] == model.MORE:
                continue
            step, = (s for s in plan.steps if model.RETRY in s.rules)
            control = self.inputs[key]["options"]
            fields = step.expect.fields
            self.assertEqual(len(fields["attemptEvents"]), 2 if control else 6)
            if model.WATCH in step.rules:
                successful = not plan.steps[plan.steps.index(step) + 1].expect.fields["hasError"]
            elif model.bulk.COLLECTION in step.rules:
                successful = fields["server"] != 0
            else:
                successful = fields["success"]
            self.assertEqual(successful, key[0] == model.LOOP and not control)
            self.assertEqual(len(fields["events"]) * 2, len(fields["attemptEvents"]))
            self.assertEqual(fields["overloadApplied"], step.request["overloadFaults"])
        for i in (15, 16):
            plan = self.plans[model.LOOP, i]
            self.assertFalse(plan.retry_reads and plan.retry_writes)
            self.assertTrue(plan.retry_reads or plan.retry_writes)

    def test_published_index_key_and_postconditions(self):
        for i, secondary in ((59, True), (60, False), (61, False), (62, True), (63, False), (64, False)):
            plan = self.plans[model.LOOP, i]
            indexes = plan.steps[-2]
            self.assertEqual(indexes.command, "listIndexes")
            names = [e.fields["name"] for e in indexes.expect.fields["rows"].members]
            self.assertEqual(names, ["_id_", "x_11"] if secondary else ["_id_"])
            if i < 63:
                build, = (s for s in plan.steps if model.catalog.BUILD in s.rules)
                self.assertEqual(build.request["models"][0]["keys"], {"x": 11})
        sample = deepcopy(self.inputs[model.LOOP, 59])
        sample["arguments"]["keys"]["x"] = 1
        with self.assertRaises(Unsupported):
            model.compile_program(sample)

    def test_client_and_collection_bulk_different_failure_channels(self):
        for i, expected in ((6, {"_id": 8, "x": 88}), (57, {"_id": 2, "x": 22})):
            valid = self.plans[model.LOOP, i]
            self.assertEqual(valid.steps[-1].expect.fields["rows"], [expected])
            rejected = self.plans[model.LOOP, i + 1]
            self.assertEqual(rejected.steps[-1].expect.fields["rows"], [])
            selected, = (s for s in rejected.steps if model.RETRY in s.rules)
            fields = selected.expect.fields
            self.assertIn("txnNumber", fields["events"][0]["command"].absent)
            if i == 6:
                self.assertIs(fields["success"], False)
                self.assertIn("result", selected.expect.absent)
                self.assertIs(fields["exception"].fields["topLevelError"], True)
                self.assertEqual(fields["exception"].fields["errorReply"].fields["code"], 2)
            else:
                self.assertEqual(fields["server"], Long(0))
                self.assertEqual(fields["reply"].fields["nInserted"], 0)
                self.assertEqual(fields["domain"], "server")

    def test_watch_handles_do_not_imply_open_cursors(self):
        for index in (4, 17, 35):
            for failure in (False, True):
                plan = self.plans[model.LOOP, index + int(failure)]
                opened, status, close = plan.steps[1:4]
                self.assertTrue(opened.expect.fields["success"])
                self.assertEqual(status.expect.fields["hasError"], failure)
                if failure:
                    self.assertEqual(status.expect.fields["domain"], "server")
                    self.assertEqual(status.expect.fields["code"], 2)
                    self.assertEqual(close.expect.fields["events"], [])
                else:
                    batch = opened.expect.fields["attemptEvents"][-1].fields
                    kill, = close.expect.fields["events"]
                    self.assertEqual(kill["name"], "killCursors")
                    self.assertEqual(kill["command"].fields["cursors"][0].name, batch["id"].name)

    def test_pool_notifications_have_their_own_observer(self):
        entry, = (s for s in sources.rows("assertions") if s["suite"] == model.PREFIX + model.POOL + ".json")
        self.assertEqual([s["observerHistory"] for s in entry["sites"] if s.get("channel") == "cmap"],
                         ["pool-overload-checkin"] * 7)
        self.assertTrue(all("observerHistory" not in s for s in entry["sites"] if "channel" not in s))

    def test_catalog_scope_and_options_survive_reselection(self):
        for index in (0, 2, 8, 10, 12, 31, 33):
            plan = self.plans[model.LOOP, index]
            call = plan.steps[-2]
            events = call.expect.fields["events"]
            self.assertEqual(len(events), 3)
            self.assertEqual(events, [events[0]] * 3)
            first = events[0]
            if index in (10, 12):
                self.assertTrue(all(step.request["database"] == plan.name for step in plan.steps))
                self.assertEqual(first["database"], plan.name)
            if index in (0, 2):
                self.assertEqual(first["database"], "admin")
            if index in (2, 12):
                self.assertTrue(first["command"].fields["nameOnly"])
                with self.assertRaises(Violation):
                    check(call.expect.fields["names"], ["unrelated"], {})
            if index == 8:
                self.assertEqual(first["command"].fields["aggregate"], 1)
                with self.assertRaises(Violation):
                    check(call.expect.fields["rows"], [], {})

    def test_continuation_owns_the_cursor_and_no_repeated_rows(self):
        for index in (0, 1):
            plan = self.plans[model.MORE, index]
            step = plan.steps[-2]
            result = step.expect.fields
            first = result["attemptEvents"][1]
            self.assertEqual(first["count"], 2)
            self.assertEqual(len(result["attemptEvents"]), 8 + 2 * index)
            self.assertEqual(result["success"], index == 0)
            for event in result["events"][1:4]:
                cmd = event["command"].fields
                self.assertEqual(cmd["getMore"].name, first["id"].name)
            _, relay = driver.attempt_position(plan, "overloadFaults")
            self.assertEqual(relay.next_action("find"), "send")
            self.assertEqual(relay.next_action("getMore")["error"]["code"], 2)
            if index:
                close = result["events"][-1]["command"].fields
                self.assertEqual(close["cursors"][0].name, first["id"].name)
                with self.assertRaises(Violation):
                    check(result["rows"], [{"_id": 1, "a": 1}] * 2, {})
            else:
                self.assertEqual(result["attemptEvents"][-1]["id"], Long(0))
                self.assertEqual([doc["a"] for doc in result["rows"]], [1, 2, 3])

    def test_adaptive_policy_not_write_numbering(self):
        for index in (43, 49):
            events = self.plans[model.LOOP, index].steps[-2].expect.fields["events"]
            self.assertEqual(len(events), 3)
            self.assertTrue(all("txnNumber" in e["command"].absent for e in events))
        repeated = self.plans[model.LOOP, 37]
        self.assertEqual(repeated.steps[-1].expect.fields["rows"], [{"_id": 2, "x": 22}])
        rejected = self.plans[model.LOOP, 38]
        self.assertEqual(rejected.steps[-1].expect.fields["rows"], [])
        self.assertIn("txnNumber", rejected.steps[-2].expect.fields["events"][0]["command"].absent)

    def test_correlate_each_callback_and_both_labels(self):
        plan = self.plans[model.LOOP, 37]
        expected = plan.steps[-2].expect.fields
        events = []
        for i, phase in enumerate(("failed", "failed", "succeeded")):
            first = {"phase": "started", "commandName": "insert", "requestId": Long(i + 4)}
            last = {**first, "phase": phase}
            if phase == "failed":
                last["failure"] = expected["overloadApplied"][i]["error"]
            events.extend([first, last])
        check(expected["attemptEvents"], events, {})
        for edit in ({"requestId": Long(9)}, {"phase": "succeeded"}, {"failure": {"ok": 0, "code": 2}}):
            changed = deepcopy(events)
            changed[1].update(edit)
            with self.assertRaises(Violation):
                check(expected["attemptEvents"], changed, {})
        with self.assertRaises(Violation):
            check(expected["attemptEvents"], events[:-2], {})

    def test_no_setup_fault_or_effect_on_exhaustion(self):
        key, = [k for k, row in self.inputs.items() if k[0] == model.MAX and row["operation"] == "insertOne"]
        plan = self.plans[key]
        index, relay = driver.attempt_position(plan, "overloadFaults")
        self.assertEqual(index, 1)
        self.assertIsNone(relay.next_action("insert"))
        for _ in range(3):
            self.assertEqual(relay.next_action("insert")["error"]["code"], 2)
        self.assertEqual(plan.steps[-1].expect.fields["rows"], self.inputs[key]["documents"])
        with self.assertRaises(ValueError):
            loss.Attempts([], ["find"], ["lose"], overload=True)

    def test_no_implicit_eligibility_on_one_label_or_generic_code(self):
        for patch in ({"errorLabels": ["RetryableError"]}, {"errorLabels": ["SystemOverloadedError"]},
                      {"errorCode": 91}, {"failCommands": ["drop"]}):
            row = deepcopy(self.inputs[model.LOOP, 37])
            row["fault"]["data"].update(patch)
            with self.assertRaises(Unsupported):
                model.compile_program(row)

    def test_audit_rejects_unchecked_published_assertions(self):
        key = model.LOOP, 37
        row, plan = self.inputs[key], self.plans[key]
        fault = {"arguments": {"failPoint": row["fault"]}}
        for op in ({}, {"expectError": {"isError": True, "isClientError": False}}):
            with self.assertRaises((Violation, ValueError)):
                published.audit(row, plan, {"operations": [fault, op], "expectEvents": []})

    def test_validation_rejects_scope_and_budget_changes(self):
        plan = next(p for p in contract.overload_cases() if p.name == "driver-overload_loop_37")
        with self.assertRaisesRegex(ValueError, "overload program"):
            contract.validate([replace(plan, retry_writes=False)], contract.rulebook(), "client")
        altered = deepcopy(plan)
        altered.steps[-2].request["overloadFaults"].pop()
        with self.assertRaisesRegex(ValueError, "overload program"):
            contract.validate([altered], contract.rulebook(), "client")
