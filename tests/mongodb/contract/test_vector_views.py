from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
from mongo80 import vector_views as model
from mongo80.terms import Binary, Violation, check
import sources


class VectorPrograms(unittest.TestCase):
    def setUp(self):
        self.plans = contract.local_cases()[model.SUITE]
        self.steps = [s for p in self.plans for s in p.steps]

    def test_signatures_and_programs(self):
        functions = sources.rows("bson_vector_api")
        self.assertEqual([f["name"] for f in functions if f["inline"]],
                         ["bson_vector_packed_bit_view_write_packed"])
        self.assertEqual(len(functions), 11)
        self.assertEqual({s.request["api"] for s in self.steps}, {f["name"] for f in functions})
        self.assertEqual((len(self.plans), len(self.steps)), (26, 94))
        self.assertEqual(sum(model.example(r) is None for r in sources.rows("bson_vectors")), 1)
        self.assertTrue(all(p.profile == "driver-local" for p in self.plans))
        self.assertTrue(all(s.command is None and s.expect.fields["events"] == [] for s in self.steps))

    def test_decoding_uses_original_binary_even_after_a_successful_encode(self):
        for r in sources.rows("bson_vectors"):
            if "canonical_bson" not in r:
                continue
            program = model.example(r)
            views = [s for s in program.steps if model.VIEW in s.rules]
            self.assertEqual(len(views), 3)
            self.assertEqual(sum(s.expect.fields["value"] for s in views), int(r["valid"]))
            raw = bytes.fromhex(r["canonical_bson"])
            self.assertEqual({s.request["vector"] for s in views}, {Binary(raw[17:-1], 9)})
            if r["valid"]:
                self.assertEqual(program.steps[0].expect.fields["value"]["document"], Binary(raw))
        self.assertEqual(model.elements("int8", bytes.fromhex("030080ff")), [-128, -1])
        self.assertEqual(model.elements("packed_bit", bytes.fromhex("1005a0")), [1, 0, 1])
        self.assertEqual(model.elements("float32", bytes.fromhex("2700000080ff")), [float("-inf")])

    def test_preserve_array_error_codes_and_atomic_destination(self):
        invalid = [s.expect.fields["value"] for s in self.steps
                   if model.ARRAY in s.rules and not s.expect.fields["value"]["accepted"]]
        self.assertEqual(len(invalid), 8)
        for item in invalid:
            self.assertIn(item["code"], (1, 2))
            check(item, dict(item, message="bad value"), {})
            for replacement in ({"code": 3 - item["code"]}, {"document": Binary(b"")}, {"message": ""}):
                with self.assertRaises(Violation):
                    check(item, {**item, "message": "bad", **replacement}, {})

    def test_whole_byte_write_masks_only_ignored_bits(self):
        plan = model.packed("one", 1, b"\xff")
        _, write, past = plan.steps
        value = write.expect.fields["value"]
        self.assertEqual(value, {"accepted": True, "vector": model.PROSE[0]})
        self.assertEqual(past.expect.fields["value"], dict(value, accepted=False))
        with self.assertRaises(Violation):
            check(value, dict(value, vector=model.PROSE[1]), {})
        with patch("driver._invoke_direct") as invoke:
            fake = replace(write, request={**write.request, "offset": True})
            with self.assertRaisesRegex(ValueError, "unregistered"):
                driver.invoke_bson_vectors(None, replace(plan, steps=(plan.steps[0], fake, past)))
            invoke.assert_not_called()
