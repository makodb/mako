from dataclasses import replace
import unittest

import contract
import ledger
from mongo80.fields import compatible, values


class LedgerTests(unittest.TestCase):
    def test_statement_paths(self):
        fields = contract.coverage(command="update")["update"]["fields"]
        paths = {f["path"]: f for f in fields}
        self.assertIn("updates[].sort", paths)
        self.assertNotIn("sort", paths)
        self.assertEqual(paths["updates[].q"]["typeLabel"], "document")
        self.assertGreater(paths["updates[].q"]["occurrences"], 0)
        self.assertEqual(paths["updates[].arrayFilters"]["status"], "witnessed")
        query = {"updates": [{"multi": False}, {"multi": True}, {"q": {}}]}
        self.assertEqual(values(query, "updates[].multi"), [False, True])

    def test_malformed_witness_rejected(self):
        plan = next(p for p in contract.compile_plans() if p.name == "query-window")
        step = plan.steps[1]
        bad = replace(step, request={**step.request, "limit": True})
        with self.assertRaisesRegex(ValueError, "find.limit"):
            ledger.options([replace(plan, steps=(bad,))])
        self.assertIsNone(compatible("undetermined", 1))

    def test_result_tables_do_not_add_command_options(self):
        stats, commands = ledger.options(contract.compile_plans("all"))
        self.assertEqual(sum(stats[k] for k in ("option", "argument", "result", "unresolved")),
                         contract.sources.summary()["fieldTableRows"])
        outputs = [f["path"] for f in commands["find"]["fields"] if f["role"] == "result"]
        self.assertEqual(outputs, ["cursor", "ok"])
        self.assertEqual(commands["getLastError"]["removed"], "5.1")
        with self.assertRaisesRegex(ValueError, "unknown command"):
            ledger.options([], "imaginary")
