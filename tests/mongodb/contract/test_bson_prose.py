from dataclasses import replace
import unittest
from unittest.mock import patch

import bsoncodec
import contract
import driver
from mongo80 import bson_prose as model
from mongo80.terms import Binary, Violation, check
import sources


class BsonCorpusProse(unittest.TestCase):
    def test_coverage_and_c_signature_set(self):
        ps = contract.local_cases()[model.SUITE]
        calls = [s for p in ps for s in p.steps]
        self.assertEqual((len(ps), len(calls)), (163, 3919))
        decl = sources.rows("bson_prose_api")
        self.assertEqual(len(decl), 20)
        self.assertEqual({r["name"] for r in decl}, {s.request["api"] for s in calls})
        self.assertTrue(all(p.profile == "driver-local" for p in ps))

    def test_length_delimited_input_survives_transport(self):
        root, _, child, _, regex = model.keys().steps
        for step in (root, child, regex):
            field = "pattern" if step is regex else "key"
            wire = bsoncodec.encode(step.request)
            self.assertEqual(bsoncodec.decode(wire)[field], "a\0b")
            self.assertFalse(step.expect.fields["value"]["accepted"])
        steps = model.strings().steps
        self.assertEqual(sum(r"\u0000" in s.request["json"] for s in steps), 7)
        self.assertEqual([s.expect.fields["value"]["accepted"] for s in steps], [False] * 6 + [True] * 2)
        good = steps[-2].expect.fields["value"]["document"].data
        self.assertEqual(bsoncodec.decode(good), {"s": "a\0b"})

    def test_duplicate_inputs_bypass_the_map_decoder(self):
        self.assertEqual(model.FIRST, bsoncodec.encode({"foo": 1}))
        with self.assertRaisesRegex(Violation, "duplicate BSON key"):
            bsoncodec.decode(model.BOTH)
        build, iterate, lookups, rebuild, validate, json = model.duplicates()
        for p in (build, rebuild, json):
            value = p.steps[-1].expect.fields["value"]
            for doc in (model.FIRST, bsoncodec.encode({"foo": 2})):
                with self.assertRaises(Violation):
                    check(value, dict(value, document=Binary(doc)), {})
        self.assertEqual([s.expect.fields["value"] for s in iterate.steps],
                         [{"key": "foo", "number": 1}, {"key": "foo", "number": 2}, False])
        self.assertEqual([s.expect.fields["value"] for s in lookups.steps], [1] * 4)
        self.assertEqual([s.expect.fields["value"]["accepted"] for s in validate.steps], [True, True, False])
        self.assertEqual(json.steps[0].expect.fields["value"], '{ "foo" : 1, "foo" : 2 }')

    def test_only_registered_local_programs(self):
        p = model.keys()
        step = p.steps[0]
        fake = replace(step, request=dict(step.request, key="a"))
        with patch("driver._invoke_direct") as invoke:
            with self.assertRaisesRegex(ValueError, "unregistered"):
                driver.invoke_bson_prose(None, replace(p, steps=(fake, *p.steps[1:])))
            invoke.assert_not_called()
