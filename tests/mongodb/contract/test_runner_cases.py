from copy import deepcopy
from dataclasses import replace
import socket
import unittest
from unittest.mock import patch

import contract
import driver
import published_runner
import sources
from mongo80 import runner_cases as model
from mongo80.terms import Violation, check


class UnifiedRunnerTests(unittest.TestCase):
    def test_unused_pool_requires_silence_at_the_only_seed(self):
        plan = model.idle_pool()
        def connect(binary, port, case):
            self.assertEqual(plan, case)
            with socket.create_connection(("127.0.0.1", port), timeout=2):
                return [step.expect.fields for step in plan.steps]
        with patch.object(driver, "invoke", side_effect=connect) as invoke:
            with self.assertRaisesRegex(ValueError, "idle pool"):
                driver.observe(None, None, replace(plan, steps=plan.steps[:1]))
            invoke.assert_not_called()
            with self.assertRaisesRegex(Violation, "attempted to connect"):
                driver.observe(None, None, plan)

    def test_zero_checkout_is_an_indirect_source_witness(self):
        (row,) = [r for r in sources.rows("unified") if r["suite"] == "unified/" + model.IDLE + ".json"]
        self.assertEqual(row["history"], model.idle_pool().name)
        self.assertEqual(row["checked"], ["noConnection"])
        self.assertIn("runnerSkipLine", row)

    def test_prefix_is_scoped_to_operations_and_requires_an_ordered_match(self):
        plan = model.inserts(model.EXTRA, 1)
        setup = {"events": ["unrelated setup"]}
        first, late = {"events": ["first", "extra"]}, {"events": ["also extra"]}
        driver.runner_observations(plan, [setup, first, late])
        self.assertEqual(setup["events"], ["unrelated setup"])
        self.assertEqual(first["events"], ["first"])
        self.assertEqual(late["events"], [])
        for index in (0, 2):
            strict = model.inserts(model.EXTRA, index)
            actual = {"events": ["first", "extra"]}
            driver.runner_observations(strict, [setup, actual])
            self.assertEqual(actual["events"], ["first", "extra"])
        with self.assertRaises(ValueError):
            with patch.object(driver, "invoke") as invoke:
                driver.observe(None, 1234, replace(plan, event_limit=0))
        invoke.assert_not_called()

    def test_ignored_error_does_not_suppress_the_first_result_or_submission(self):
        plan = model.inserts(model.IGNORE, 0)
        first, second = plan.steps[1:]
        command, = first.expect.fields["events"]
        sent = {**command, "command": command["command"].fields}
        for issue in ({"success": True, "reply": {}}, {"success": False, "error": {"code": 11000}}):
            check(second.expect, {"events": [sent], **issue}, {})
            with self.assertRaises(Violation):
                check(first.expect, {"events": [sent], **issue}, {})
        with self.assertRaises(Violation):
            check(second.expect, {"events": [], "success": True}, {})

    def test_named_storage_copies_only_the_operation_callbacks(self):
        plan = model.stored()
        callbacks = [{"phase": "started", "calls": {"request": 1}}, {"phase": "succeeded", "calls": {}}]
        result = {"callbacks": deepcopy(callbacks)}
        driver.runner_observations(plan, [{"callbacks": []}, result, {}])
        result["callbacks"][0]["calls"]["request"] = 7
        self.assertEqual(result["eventEntities"], {model.ENTITY: callbacks})

    def test_cmap_has_no_command_witness(self):
        import obligations
        rows = list(zip(sources.rows("unified"), sources.rows("assertions"), strict=True))
        plans = [model.inserts(model.TYPE, 0), model.inserts(model.TYPE, 1), model.inserts(model.CMAP, 0)]
        for plan in plans:
            (row, entry), = ((r, a) for r, a in rows if r.get("history") == plan.name)
            primary = {k: v for k, v in row.items() if k != "poolObserver"}
            for site in entry["sites"]:
                self.assertEqual(site["status"], "modeled")
                if site.get("channel") == "cmap":
                    self.assertEqual(obligations.disposition(primary, site), ("open", None))
                    self.assertEqual(site["observerHistory"], row["poolObserver"]["history"])
                else:
                    self.assertNotIn("observerHistory", site)

    def test_distinct_marks_the_comment_as_an_option_and_rejects_another_type(self):
        for index in range(2):
            plan = model.distinct(index)
            call = plan.steps[-1]
            self.assertNotIn("comment", call.request["command"])
            event, = call.expect.fields["events"]
            command = event["command"]
            check(command, {**call.request["command"], **call.request["opts"]}, {})
            with self.assertRaises(Violation):
                check(command, {**call.request["command"], "comment": model.COMMENTS[1-index]}, {})

    def test_source_audit_checks_group_type_and_prefix_policy(self):
        for name, index, key, initial, changed in ((model.EXTRA, 1, "ignoreExtraEvents", True, False),
                                                   (model.TYPE, 0, "eventType", "command", "cmap")):
            plan = model.inserts(name, index)
            cmd = {"insert": "coll0", "documents": [{"_id": index + 1}]}
            event = {"commandStartedEvent": {"commandName": "insert", "command": cmd}}
            groups = [{"client": "client0", key: initial, "events": [event]}]
            if name == model.TYPE:
                groups.append({"client": "client0", "eventType": "cmap", "events": [{"connectionReadyEvent": {}}]})
            self.assertEqual(published_runner.insert_events(groups, name, index, plan), ["commandEvents"])
            groups[0][key] = changed
            with self.assertRaises(ValueError):
                published_runner.insert_events(groups, name, index, plan)

    def test_open_cursor_survives_a_get_more_and_is_killed_on_close(self):
        plan = model.cursor()
        opened, primed, first, second, third, closed = plan.steps[-7:-1]
        self.assertEqual(opened.request["database"], plan.steps[0].request["database"])
        self.assertEqual(opened.request["opts"], {"batchSize": 2})
        self.assertEqual(primed.expect.fields["row"], first.expect.fields["row"])
        self.assertEqual([call.expect.fields["row"] for call in (first, second, third)],
                         [{"_id": 1}, {"_id": 2}, {"_id": 3}])
        self.assertFalse(first.expect.fields["events"] or second.expect.fields["events"])
        for step in (primed, third, closed):
            self.assertEqual([e["phase"] for e in step.expect.fields["callbacks"]], ["started", "succeeded"])
        def reply(step):
            return step.expect.fields["callbacks"][1]["calls"]["mongoc_apm_command_succeeded_get_reply"]
        live = reply(primed).fields["cursor"].fields["id"]
        env = {}
        check(live, model.Long(42), env)
        for wrong in (model.Long(0), 42):
            with self.assertRaises(Violation):
                check(live, wrong, {})
        for reference in (third.expect.fields["events"][0]["command"].fields["getMore"],
                          reply(third).fields["cursor"].fields["id"],
                          closed.expect.fields["events"][0]["command"].fields["cursors"][0]):
            check(reference, model.Long(42), env)
            with self.assertRaises(Violation):
                check(reference, model.Long(43), env)
        check(reply(closed), {"ok": 1}, env)
        with self.assertRaises(Violation):
            check(reply(closed), {"ok": 1, "cursorsKilled": [model.Long(43)]}, env)

    def test_invalid_find_correlates_failure_without_a_row(self):
        fields = model.rejected_find().steps[-2].expect.fields
        self.assertEqual(fields["events"][0]["database"], "command-monitoring-tests")
        self.assertEqual([e["phase"] for e in fields["callbacks"]], ["started", "failed"])
        self.assertFalse(fields["success"])
        self.assertEqual(fields["rows"], [])
        failure = fields["callbacks"][1]["calls"]["mongoc_apm_command_failed_get_reply"]
        env = {}
        check(failure, {"ok": 0, "code": 2, "errmsg": "invalid query"}, env)
        with self.assertRaises(Violation):
            check(fields["error"], {"domain": "server", "code": 3, "message": "other"}, env)
