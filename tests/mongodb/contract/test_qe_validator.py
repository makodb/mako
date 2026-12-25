import unittest

from mongo80 import qe_validator as v, queryable as q
from mongo80.terms import Violation, check
import published_qe_validator as audit
import sources


class ValidatorTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("qe_inputs")

    def test_all_declared_cases_with_and_without_automatic_errors(self):
        entries = [c for c in sources.rows("conditional") if c["model"] == "qe_validator"]
        self.assertEqual(entries, list(audit.cases(self.inputs)))
        self.assertEqual(len(entries), 14)
        self.assertCountEqual([c["explicitHistory"] for c in entries if "explicitHistory" in c],
                              [p.name for p in v.histories(self.inputs)])
        for entry in entries:
            if "explicitHistory" not in entry:
                self.assertEqual(entry["operations"][-1]["expectError"], {"errorContains": v.MESSAGE})

    def test_rejected_comparisons_keep_their_automatic_analysis_requirement(self):
        for family in (v.QUERYABLE, v.CLASSIC):
            for i in (1, 3, 5):
                e = v.Example(family, i)
                self.assertTrue(e.rejected())
                with self.assertRaises(ValueError):
                    e.program(self.inputs)

    def test_server_controls_require_the_mapped_path_in_the_independent_readback(self):
        entries = [r for r in audit.cases(self.inputs) if "controlHistory" in r]
        plans = {h.name: h for h in v.server_controls(self.inputs)}
        self.assertEqual(len(plans), 6)
        self.assertCountEqual(plans, [r["controlHistory"] for r in entries])
        for r in entries:
            self.assertEqual(r["requires"], ["automaticQueryAnalysis"])
            self.assertNotIn("explicitHistory", r)
            self.assertEqual(r["controlOperations"], [len(r["operations"]) - 1])
            self.assertEqual(r["operations"][-1]["expectError"], {"errorContains": v.MESSAGE})
            h = plans[r["controlHistory"]]
            e = v.Example(v.QUERYABLE if "fle2v2" in r["suite"] else v.CLASSIC, r["testIndex"])
            enabled, = [s for s in h.steps if "bypassQueryAnalysis" in s.request]
            self.assertIs(enabled.request["bypassQueryAnalysis"], True)
            for s in h.steps[1:]:
                rules = (v.CONTROL, "client.api_omitted") if s.expect.fields["events"] else (v.CONTROL,)
                self.assertEqual(s.rules, rules)
            events = [a["command"] for s in h.steps for a in s.expect.fields["events"] if a["name"] == e.mode
                      and a["command"].fields[e.mode] == e.coll]
            self.assertTrue(events)
            command = e.command()
            self.assertEqual(events[-1].fields.get("validator"), command.get("validator"))
            self.assertEqual(events[-1].fields.get("indexes"), command.get("indexes"))
            self.assertEqual(h.steps[-1].request["clientSlot"], 1)
            rows = h.steps[-1].expect.fields["rows"].members
            if e.mode == "createIndexes":
                bad = {**e.index_model(), "partialFilterExpression": {v.VALID: "foo"}}
                with self.assertRaises(Violation):
                    check(rows[1], bad, {})
            else:
                bad = {"name": e.coll, "options": {"validator": {v.VALID: "foo"}}}
                with self.assertRaises(Violation):
                    check(rows[-1], bad, {})
            with self.assertRaises(ValueError):
                v.Example(e.file, e.index - 1).server_control(self.inputs)

    def test_collection_and_index_readback(self):
        for family in (v.QUERYABLE, v.CLASSIC):
            for i in (0, 2, 4):
                e = v.Example(family, i)
                plan = e.program(self.inputs)
                self.assertEqual(plan.steps[-1].request["clientSlot"], 1)
                mode = "encryptedFieldsMap" if e.mapped else "schemaMap"
                opts, = [s.request[mode] for s in plan.steps if mode in s.request]
                self.assertEqual(opts, e.options()[mode])
                if i == 4:
                    indexes = plan.steps[-1].expect.fields["rows"]
                    self.assertEqual(len(indexes.members), 3 if e.mapped else 2)
                    partial = indexes.members[1]
                    check(partial, e.index_model(), {})
                    with self.assertRaises(Violation):
                        check(partial, dict(e.index_model(), partialFilterExpression={q.INDEXED: "foo"}), {})
                else:
                    row = plan.steps[-1].expect.fields["rows"].members[-1]
                    with self.assertRaises(Violation):
                        check(row, {"name": e.coll, "options": {}}, {})
