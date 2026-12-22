from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
import published_runner
import sources
from mongo80 import runner_cases as model
from mongo80.terms import Violation, check


class UnifiedRunnerTests(unittest.TestCase):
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
        rows = list(zip(sources.rows("unified"), sources.rows("assertions"), strict=True))
        plans = [model.inserts(model.TYPE, 0), model.inserts(model.TYPE, 1), model.inserts(model.CMAP, 0)]
        for plan in plans:
            entry, = (a for row, a in rows if row.get("history") == plan.name)
            for site in entry["sites"]:
                self.assertEqual(site["status"], "open" if site.get("channel") == "cmap" else "modeled")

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
