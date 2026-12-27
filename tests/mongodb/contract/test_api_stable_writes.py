from collections import Counter
from dataclasses import replace
import unittest

from mongo80 import api_stable_writes as m
from mongo80.terms import Violation, check, same_pattern
import release_idl
import release_inputs
import run
import sources


class StableWrites(unittest.TestCase):
    def test_exact_declarations_including_shared_variant_names(self):
        rows = sources.rows("declarations")
        types = {r["symbol"]: r for r in rows if "command" not in r}
        operations = {"BulkWrite" + key.title() + "Op": key for key in ("insert", "update", "delete")}
        paths = []
        excluded = set()
        for row in rows:
            name = row.get("command")
            if name not in m.FIELDS:
                continue
            for path, f in release_idl.declarations(row, types):
                if f.get("stability") == "stable":
                    if name == "delete" and path.startswith("runtimeConstants."):
                        excluded.add(path)
                    else:
                        paths.append((name, path, operations.get(f["symbol"])))
        self.assertEqual(len(paths), 81)
        self.assertEqual(len(excluded), 4)
        self.assertCountEqual(m.inputs(), paths)
        duplicates = Counter((c, p) for c, p, op in paths)
        self.assertEqual({p for (c, p), n in duplicates.items() if n == 2},
                         {"ops[].filter", "ops[].multi", "ops[].hint", "ops[].collation"})
        for cmd, path, op in paths:
            target, request, _, rows = m.statement("case", cmd, path, op)
            self.assertEqual(target, "admin" if cmd == "bulkWrite" else "case")
            self.assertEqual(len(list(release_inputs.occurrences(request, path))), 1)
            if op:
                self.assertEqual(set(request["ops"][0]) & m.OPERATIONS.keys(), {op})
            self.assertFalse(same_pattern(rows, m.writer.ROWS))

    def test_c_and_wire_get_the_same_explicit_fields(self):
        for cmd, path, op in m.inputs():
            h = m.history(cmd, path, op, driver=False)
            c = m.history(cmd, path, op, driver=True)
            trial, call = h.steps[2], c.steps[3]
            event = call.expect.fields["events"][0]
            self.assertEqual(event["name"], cmd)
            self.assertTrue(event["command"].fields["apiStrict"])
            self.assertNotIn("apiStrict", call.request["command"])
            self.assertTrue(same_pattern(trial.expect, call.expect.fields["reply"]))
            self.assertIsNone(trial.sequence)
            if cmd in m.SEQUENCES:
                other = m.history(cmd, path, op, driver=False, sequence=True)
                self.assertEqual(other.steps[2].sequence, m.SEQUENCES[cmd])
                self.assertTrue(same_pattern(trial.expect, other.steps[2].expect))
                self.assertEqual(set(other.steps[2].request), set(trial.request))
            self.assertTrue(run.independent_tail(c, 4))
            self.assertFalse(run.independent_tail(replace(h, steps=(*h.steps[:3], h.steps[1])), 3))

    def test_different_bulk_results_for_shared_filters(self):
        for op in ("delete", "update"):
            plan = m.history("bulkWrite", "ops[].filter", op, driver=False)
            reply = plan.steps[2].expect.fields
            self.assertEqual(reply["nModified"], int(op == "update"))
            self.assertEqual(reply["nDeleted"], int(op == "delete"))
            rows = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
            with self.assertRaises(Violation):
                check(rows, m.writer.ROWS, {})

    def test_mutation_survives_suppressed_results(self):
        plan = m.history("bulkWrite", "errorsOnly", driver=False)
        batch = plan.steps[2].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(batch, [])
        self.assertEqual(plan.steps[2].expect.fields["nModified"], 1)
        before, after = (s.expect.fields["cursor"].fields["firstBatch"] for s in (plan.steps[1], plan.steps[3]))
        self.assertEqual((before[0]["k"], after[0]["k"]), (9, 10))
