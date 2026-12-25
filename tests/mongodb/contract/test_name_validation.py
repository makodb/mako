from dataclasses import replace
import unittest

import contract
from mongo80 import name_validation as n
from mongo80.terms import Violation, check


class BucketNames(unittest.TestCase):
    def test_boundary_in_bytes_and_embedded_nul(self):
        import bsoncodec
        bad_nul, ascii_case, utf_case = n.buckets()
        key = bad_nul.steps[0].request["opts"]["bucketName"]
        self.assertEqual(bsoncodec.element(key), (2, b"\x07\x00\x00\x00fs\0bad\0"))
        self.assertTrue(bad_nul.steps[0].expect.fields["invalidNamespace"])
        for p in (ascii_case, utf_case):
            bad, good, find, destroy = p.steps
            self.assertTrue(bad.expect.fields["invalidArgument"])
            self.assertFalse(bad.expect.fields["invalidNamespace"])
            self.assertEqual(len(bad.request["opts"]["bucketName"].encode()), 121)
            accepted = good.request["opts"]["bucketName"]
            self.assertEqual(len(accepted.encode()), 120)
            self.assertEqual(find.expect.fields["events"][0]["command"].fields["find"], accepted + ".files")
            self.assertTrue(destroy.request["api"].endswith("_destroy"))

    def test_no_truncated_bucket_is_admissible(self):
        _, p, *_ = n.histories()
        bad = p.steps[0]
        bad = replace(bad, request={**bad.request, "opts": {"bucketName": "fs"}})
        with self.assertRaisesRegex(ValueError, "invalid namespace check"):
            contract.validate([replace(p, steps=(bad, *p.steps[1:]))], contract.rulebook(), "client")


class DottedNames(unittest.TestCase):
    def test_constructor_succeeds_but_write_is_rejected_before_dispatch(self):
        plan = n.writes()
        for i in (0, 2):
            step = plan.steps[i]
            self.assertEqual(step.request.get("viaDatabase", False), bool(i))
            self.assertEqual(step.request["database"], "foo.bar")
            self.assertEqual(step.request["collection"], "coll")
            self.assertIsNone(step.command)
            observed = {"collectionName": "coll", "success": False, "events": [],
                        "error": {"invalidNamespace": True, "message": 'database name invalid: contains "."'}}
            if i:
                observed["databaseName"] = "foo.bar"
            check(step.expect, observed, {})
            with self.assertRaises(Violation):
                check(step.expect, {**observed, "events": [{"name": "insert"}]}, {})
            with self.assertRaises(Violation):
                check(step.expect, {**observed, "error": {"invalidNamespace": False, "message": "rejected"}}, {})
            count = plan.steps[i + 1]
            self.assertEqual(count.request["database"], "foo")
            self.assertEqual(count.request["command"]["count"], "bar.coll")
            self.assertEqual(count.expect.fields["reply"].fields["n"].value, 0)

    def test_allow_dots_in_collection_and_require_all_controls(self):
        plan = next(n.histories())
        for step in plan.steps[4:8]:
            self.assertEqual(step.request["database"], "foo")
            self.assertEqual(step.request["collection"], "bar.coll")
            event, = step.expect.fields["events"]
            self.assertEqual(event["command"].fields[step.command], "bar.coll")
        self.assertEqual(plan.steps[-1].expect.fields["reply"].fields["n"].value, 2)
        with self.assertRaisesRegex(ValueError, "invalid namespace check"):
            contract.validate([replace(plan, steps=plan.steps[2:])], contract.rulebook(), "client")
