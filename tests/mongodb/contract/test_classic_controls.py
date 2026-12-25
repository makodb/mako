import unittest

from mongo80 import classic_controls as controls, classic_crud as m, queryable as q
from mongo80.terms import Violation, check
import published_classic_crud
import sources


class OrdinaryControls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.plans = {p.name: p for p in controls.histories(cls.inputs)}

    def test_source_links_require_exact_seed_and_no_automatic_operations(self):
        items = [entry for entry in published_classic_crud.cases(self.inputs)
                 if "controlHistory" in entry or entry.get("explicitCheck") == "clientArgument"]
        self.assertEqual(len(items), 9)
        self.assertEqual(len(self.plans), 9)
        for row in items:
            self.assertEqual(row["requires"], ["automaticQueryAnalysis", "aws"])
            self.assertIn("expectError", row["operations"][0])
            if "controlHistory" in row:
                self.assertEqual(row["controlOperations"], [0])
                self.assertNotIn("explicitHistory", row)
            plan = self.plans[row.get("controlHistory") or row["explicitHistory"]]
            self.assertTrue(all(s.request["clientSlot"] == 1 for s in plan.steps))
            docs = q.vault.decoded(row["initialData"][0]["documents"])
            self.assertEqual([s.request["documents"] for s in plan.steps if "documents" in s.request],
                             [docs] if docs else [])
            self.assertEqual(plan.steps[-1].command, "find")
            self.assertNotIn("killOp", [s.command for s in plan.steps])

    def test_random_predicate_never_matches_the_stored_binary(self):
        actions = []
        for case in m.cases():
            if not case.random_query:
                continue
            h = controls.program(case, self.inputs)
            action, read = h.steps[-2:]
            actions.append(action.command)
            self.assertIn(controls.RANDOM, action.rules)
            if action.command == "update":
                self.assertEqual(action.request["filter"], {"random": "abc"})
                with self.assertRaises(Violation):
                    check(action.expect.fields["reply"], {"matchedCount": 1, "modifiedCount": 1, "upsertedCount": 0}, {})
            if action.command == "find":
                with self.assertRaises(Violation):
                    check(action.expect.fields["rows"], [{"_id": 2}], {})
            check(read.expect.fields["rows"], h.steps[-3].request["documents"], {})
        self.assertCountEqual(actions, ["update", "update", "aggregate", "find", "distinct"])

    def test_rename_moves_the_original_bytes_and_validation_keeps_empty_state(self):
        renamed = controls.program(m.Case(m.UPDATE, 4), self.inputs)
        before, = renamed.steps[-3].request["documents"]
        expected = renamed.steps[-1].expect.fields["rows"]
        check(expected, [{"_id": 1, "random": before[m.FIELD]}], {})
        with self.assertRaises(Violation):
            check(expected, [before], {})
        failed = controls.program(m.Case(m.ALIAS, 1), self.inputs)
        call = failed.steps[-2]
        self.assertTrue(call.request["opts"]["upsert"])
        check(call.expect.fields["error"], {"code": 121, "message": "error", "domain": "server"}, {})
        with self.assertRaises(Violation):
            check(failed.steps[-1].expect.fields["rows"], [{"_id": 1}], {})

    def test_local_argument_and_remote_command_errors_are_distinct(self):
        local = controls.program(m.Case(m.UPDATE, 5), self.inputs).steps[-2]
        server = controls.program(m.Case(m.AGG, 3), self.inputs).steps[-2]
        self.assertEqual(local.expect.fields["events"], [])
        self.assertEqual(server.request["database"], "default")
        self.assertEqual(len(server.expect.fields["events"]), 1)
        self.assertEqual(server.request["command"]["aggregate"], 1)
        self.assertEqual(server.expect.fields["error"].fields["domain"], "server")
        with self.assertRaises(ValueError):
            controls.program(m.Case(m.COMMAND, 1), self.inputs)
        with self.assertRaises(ValueError):
            controls.program(m.Case(m.COUNT), self.inputs)
