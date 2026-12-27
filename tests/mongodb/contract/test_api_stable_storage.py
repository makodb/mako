from dataclasses import replace
import unittest

from mongo80 import api_stable_storage as m
from mongo80.terms import Violation, check
import run


def first(step):
    return step.expect.fields["cursor"].fields["firstBatch"][0]


class StableStorage(unittest.TestCase):
    def test_lifetime_disappears_from_the_backing_collection(self):
        for custom in (True, False):
            h = m.series(custom, driver=False)
            public, buckets, read = h.steps[-3:]
            self.assertEqual(buckets.request["filter"]["name"], "system.buckets." + m.COLL)
            self.assertEqual(public.request["filter"]["name"], m.COLL)
            opts = first(buckets).fields["options"]
            check(opts, {}, {})
            for bad in ("off", 0, 172800):
                with self.assertRaises(Violation):
                    check(opts, {"expireAfterSeconds": bad}, {})
            batch = read.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(len(batch), 2)
            self.assertEqual(batch[0]["_id"], batch[1]["_id"])
            with self.assertRaises(Violation):
                check(batch, batch[:1], {})
            self.assertTrue(run.independent_tail(h, 3))
            self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 3))

    def test_capped_setup_is_outside_strict_version_one(self):
        for driver in (False, True):
            h = m.capped(driver=driver)
            for i, step in enumerate(h.steps):
                wire = step.request
                if driver:
                    wire = step.request["command"]
                    event = step.expect.fields["events"][0]["command"].fields
                    for key in ("apiStrict", "apiVersion"):
                        self.assertEqual(wire.get(key), event.get(key))
                if i:
                    self.assertIs(wire["apiStrict"], True)
                    self.assertEqual(wire["apiVersion"], "1")
                else:
                    self.assertNotIn("apiStrict", wire)
                    self.assertNotIn("apiVersion", wire)
            self.assertEqual(len([s for s in h.steps if s.command == "insert"]), 5)

    def test_clustered_index_matches_collection(self):
        for ttl in (True, False):
            h = m.clustered(ttl, driver=False)
            opts = first(h.steps[1]).fields["options"]
            spec = h.steps[0].request["clusteredIndex"]
            check(first(h.steps[2]), {**spec, "clustered": True}, {})
            content = {"clusteredIndex": spec}
            check(opts, {**content, "expireAfterSeconds": 86400} if ttl else content, {})
            with self.assertRaises(Violation):
                check(opts, content if ttl else {**content, "expireAfterSeconds": 86400}, {})
