from dataclasses import replace
import unittest

import contract
import helper_target
from mongo80 import vector_helpers as model
from mongo80.terms import Binary, Violation, check
import sources


class VectorHelpers(unittest.TestCase):
    def setUp(self):
        self.plan = model.program(sources.rows("bson_vectors"))
        self.step, = self.plan.steps

    def test_encoding_and_decoding_are_independent(self):
        self.assertEqual(contract.compile_plans(model.SUITE), [self.plan])
        expected = self.step.expect
        self.assertEqual(len(expected["encoded"]), 23)
        self.assertEqual(sum(v["value"] is not False for v in expected["encoded"]), 10)
        self.assertEqual(len(expected["decoded"]), 18)
        self.assertEqual(sum(v["value"] is not False for v in expected["decoded"]), 12)
        self.assertEqual(len(expected["documents"]), 28)
        self.assertEqual([p["case"] for p in expected["decoded"] if p["value"] and p["value"]["warnings"]],
                         [16, 23])
        self.assertEqual(expected["encoded"][-2], {"case": 23, "value": False})
        self.assertEqual(expected["encoded"][-1]["value"], Binary(bytes((16, 7, 128)), 9))
        self.assertEqual(expected["decoded"][-2]["value"], {"dtype": "PACKED_BIT", "data": [255],
                                                          "warnings": ["DeprecationWarning"], "padding": 7})

    def test_warning_and_both_forms_of_equality_are_required(self):
        expected = self.step.expect
        comparison = expected["equality"]
        self.assertEqual(comparison, dict(bytes12=False, bytes13=True, vector12=False, vector13=True))
        for key in comparison:
            with self.assertRaises(Violation):
                check(comparison, {**comparison, key: not comparison[key]}, {})
        warning = expected["decoded"][-2]["value"]
        with self.assertRaises(Violation):
            check(warning, dict(warning, warnings=[]), {})

    def test_changed_padding_type_blocked_before_database_access(self):
        step = self.step
        args = step.request["cases"]
        altered = dict(args[0], padding=False)
        fake = replace(step, request=dict(step.request, cases=[altered, *args[1:]]))
        with self.assertRaisesRegex(ValueError, "unreviewed"):
            helper_target.observe(1, replace(self.plan, steps=(fake,)))
