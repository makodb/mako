from copy import deepcopy
import unittest

import contract
import published_watches as published
import sources
from mongo80 import watch_failures, watch_programs as model
from mongo80.terms import Kind, Millis, Timestamp, Unsupported, Violation, check


class PublishedWatches(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {(r["suite"], r["testIndex"]): r for r in sources.rows("watch_programs")}
        cls.cases = {key: model.compile_program(row) for key, row in cls.rows.items()}

    def test_comments_propagate_to_each_observed_command_only(self):
        for i in (1, 3, 4):
            key = model.BASE, i
            plan, offsets = self.cases[key]
            comment = self.rows[key]["steps"][0]["arguments"]["comment"]
            self.assertEqual(plan.steps[offsets[0]].request["opts"]["comment"], comment)
            for call in plan.steps:
                for event in call.expect.fields["events"]:
                    command = event["command"].fields
                    if call.command in ("aggregate", "getMore"):
                        self.assertEqual(command["comment"], comment)
                        if call.command == "aggregate":
                            self.assertNotIn("comment", command["pipeline"][0]["$changeStream"])
                    else:
                        self.assertNotIn("comment", command)
        damaged = deepcopy(plan)
        damaged.steps[offsets[-1]].expect.fields["events"][0]["command"].fields["comment"] = "value"
        with self.assertRaisesRegex(ValueError, "published watch"):
            contract.validate([damaged], contract.rulebook(), "client")

    def test_projected_fields_do_not_change_the_token_type(self):
        for i in (7, 8, 9, 10, 12):
            plan, offsets = self.cases[model.BASE, i]
            result = plan.steps[offsets[-1]].expect.fields["event"]
            self.assertIs(result["_id"], Kind.TOKEN)
            check(result, {**result, "_id": {"opaque": True}}, {})
            for token in (None, 2, {}):
                with self.assertRaises(Violation):
                    check(result, {**result, "_id": token}, {})
            if i == 9:
                self.assertEqual(result["ns"], {"viewOn": "db.coll"})
            if i == 12:
                self.assertEqual(result["optype"], "insert")
                self.assertNotIn("operationType", result)
        for bad in ({"_id": 0}, {"ns": 1, "ns.viewOn": "bad"}, {"ns": "$unknown"}):
            with self.assertRaises(Unsupported):
                model.project(bad, {"db": "contract", "coll": "x"})

    def test_each_time_must_be_present_with_the_right_bson_type(self):
        for key in ((model.CLOCK, 0), (model.BASE, 23)):
            plan, offsets = self.cases[key]
            event = plan.steps[offsets[-1]].expect.fields["event"]
            for field, wrong in (("clusterTime", Millis(20)), ("wallTime", Timestamp(3))):
                with self.assertRaises(Violation):
                    check(event.fields[field], wrong, {})
                with self.assertRaisesRegex(ValueError, "timestamp"):
                    published.event_fields({field: {"$$exists": True}}, {field: wrong}, "x")

    def test_failed_handle_and_failed_iteration_have_different_call_sequences(self):
        for row in sources.rows("watch_failures"):
            plan, offsets = watch_failures.compile_program(row)
            last = offsets[-1]
            opening = last == offsets[0]
            self.assertIs(plan.steps[last].expect.fields["success"], opening)
            error = plan.steps[last + 1].expect.fields
            self.assertIs(error["hasError"], True)
            self.assertEqual(error["domain"], "server")
            commands = [s.command for s in plan.steps if s.command]
            self.assertEqual(commands.count("aggregate"), 1)
            if opening:
                self.assertEqual(plan.steps[last].request["opts"], {})
                self.assertEqual(plan.steps[last].expect.fields["events"][0]["command"].fields["cursor"], {})
                self.assertNotIn("killCursors", commands)
                self.assertNotIn("getMore", commands)
                self.assertEqual(error["code"], 40573 if plan.profile == "standalone" else 40324)
            else:
                self.assertEqual(error["code"], 280)
                self.assertIn("event", plan.steps[last].expect.absent)
                self.assertEqual(commands.count("getMore"), 1)
                self.assertEqual(plan.steps[offsets[0] + 2].expect.fields["token"],
                                 plan.steps[last + 2].expect.fields["token"])
                with self.assertRaises(Violation):
                    check(error["reply"].fields["errorLabels"], ["ResumableChangeStreamError"], {})

    def test_only_the_document_root_accepts_unspecified_fields(self):
        published.exact_children({"cursor": {}}, {"aggregate": "x", "cursor": {}}, "command")
        for source, prediction in (({"cursor": {}}, {"cursor": {"batchSize": 1}}),
                                   ({"pipeline": [{"$changeStream": {}}]},
                                    {"pipeline": [{"$changeStream": {"showExpandedEvents": True}}]})):
            with self.assertRaisesRegex(ValueError, "nested document"):
                published.exact_children(source, prediction, "command")
