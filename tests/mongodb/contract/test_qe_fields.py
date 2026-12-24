from copy import deepcopy
import unittest

import conditional
from mongo80 import qe_catalog as c, qe_explicit as x, qe_fields as f, queryable as q
from mongo80.terms import Violation, check
import published_qe_catalog as catalog
import published_qe_fields as fields
import sources


class FieldTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.records = sources.rows("conditional")

    def test_exact_source_cases_and_assertion_coverage(self):
        for label, cases, count, total in (("qe_catalog", catalog.cases(), 10, 144),
                                           ("qe_fields", fields.cases(self.inputs), 7, 34)):
            actual = [r for r in self.records if r["model"] == label]
            self.assertEqual(len(actual), count)
            self.assertTrue(conditional.identical(actual, list(cases)))
            self.assertEqual(sum(len(list(conditional.operation_sites(r))) for r in actual), total)
        wrong = [r for r in self.records if "Rangev2-WrongType" in r["suite"]]
        self.assertEqual([len(r["operations"]) for r in wrong], [1, 2])
        self.assertTrue(all(r["explicitHistory"] == "qe-field-range-wrong-type"
                            and r["explicitCheck"] == "reject" for r in wrong))
        self.assertEqual(wrong[0]["fileRequirements"][0]["maxServerVersion"], "8.99.99")

    def test_wrong_type_field_control_preserves_trim_width_and_sort(self):
        plan, = [p for p in f.histories(self.inputs) if p.name == "qe-field-range-wrong-type"]
        steps = plan.steps
        local, = [s.request["encryptedFieldsMap"] for s in steps if "encryptedFieldsMap" in s.request]
        opts = local[q.NAMESPACE]["fields"][0]["queries"]
        self.assertIs(type(opts["trimFactor"]), f.Long)
        trim, = [s.request["trimFactor"] for s in steps if "trimFactor" in s.request]
        self.assertIs(type(trim), int)
        self.assertEqual(trim, 1)
        self.assertEqual([s.request["value"] for s in steps if x.REJECT in s.rules], [0.0])
        self.assertEqual(sum(x.BOUND in s.rules for s in steps), 1)
        self.assertEqual([s.request["opts"] for s in steps if x.FIND in s.rules], [{"sort": {"_id": 1}}])

    def test_map_controls_namespace_lookup(self):
        for case in f.CASES:
            plan = f.program(self.inputs, case)
            seen = [(e["name"], e["database"]) for s in plan.steps if "clientSlot" not in s.request
                    for e in s.expect.fields["events"]]
            self.assertEqual(("listCollections", q.DB) in seen, case in (f.PLAIN, f.DECRYPT))
            self.assertEqual(("find", q.vault.DB) in seen, case in (f.LOCAL, f.DECRYPT))
            self.assertEqual(plan.steps[-1].request["clientSlot"], 1)
            self.assertEqual(plan.steps[-1].expect.fields["rows"], [f.document(self.inputs, case)])
        bad = deepcopy(self.inputs)
        bad[0]["examples"]["mapped"]["$binary"]["subType"] = "00"
        with self.assertRaises(ValueError):
            f.program(bad, f.DEFAULTS)

    def test_omitted_range_options(self):
        plan = f.default_range(self.inputs)
        self.assertFalse(any("trimFactor" in s.request or "sparsity" in s.request for s in plan.steps))
        schema = plan.steps[3].request["opts"]["encryptedFields"]
        self.assertEqual(set(schema["fields"][0]["queries"]), {"min", "max", "contention", "queryType"})
        self.assertEqual([len(d[q.SAFE]) for d in plan.steps[-2].expect.fields["rows"]], [2, 2])

    def test_mapped_explicit_and_remote_lookup_order(self):
        for i, commands in ((0, ["create", "create", "create", "createIndexes"]),
                            (3, ["create"]), (9, ["create"] * 3),
                            (8, ["create"] * 3 + ["listCollections", "createIndexes"])):
            call = c.Case(i).create()
            self.assertEqual([event["name"] for event in call.expect.fields["events"]], commands)
        for i in (2, 7, 8):
            final = c.Case(i).drop(final=True)
            names = [e["name"] for e in final.expect.fields["events"]]
            self.assertEqual(names, (["listCollections"] if i == 8 else []) + ["drop"] * 3)
            self.assertEqual("encryptedFields" in final.request["opts"], i == 7)
            for event in final.expect.fields["events"][-3:]:
                cmd = event["command"]
                with self.assertRaises(Violation):
                    check(cmd, {**cmd.fields, "encryptedFields": c.FIELDS}, {})

    def test_invalid_collection_names_are_a_late_server_error(self):
        case = c.Case(9)
        op = case.create()
        self.assertFalse(op.expect.fields["success"])
        pattern = op.expect.fields["error"]
        check(pattern, {"domain": "server", "message": c.MESSAGE + " the prefix"}, {})
        for domain, message in (("other", c.MESSAGE), ("server", "unrelated error")):
            with self.assertRaises(Violation):
                check(pattern, {"domain": domain, "message": message}, {})
        inspect, = case.inspect()
        self.assertEqual([r.fields["name"] for r in inspect.expect.fields["rows"].members],
                         ["invalid_esc_name", "invalid_ecoc_name"])
