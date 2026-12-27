"""The matching key pattern cannot stand in for the surviving named index."""

from copy import deepcopy
import unittest

from mongo80 import collated_indexes as model, stable_client
from mongo80.terms import Violation, check


class CollatedIndexes(unittest.TestCase):
    def test_enumerate_both_orders_both_targets_and_both_construction_forms(self):
        cases = list(stable_client.ordinary(model.clients()))
        self.assertEqual(len({p.name for p in cases}), 9)
        combinations = set()
        for p in cases[:-1]:
            builds = [step for step in p.steps if step.command == "createIndexes"]
            models = [m for step in builds for m in step.request["models"]]
            self.assertEqual([m["keys"] for m in models], [{"word": 1}] * 2)
            opts = [m["options"] for m in models]
            self.assertCountEqual(opts, [{}, {"name": "sensitive", "collation": {"locale": "en_US", "strength": 3}}])
            drop, = [step for step in p.steps if step.command == "dropIndexes"]
            deleted = drop.request["index"]
            combinations.add((len(builds), opts.index({}), deleted))
            _, listing, failed, success, cleanup = p.steps[-5:]
            self.assertEqual((listing.command, cleanup.command), ("listIndexes", "drop"))
            self.assertEqual(failed.request["opts"]["hint"], deleted)
            self.assertFalse(failed.expect.fields["success"])
            self.assertNotEqual(success.request["opts"]["hint"], deleted)
            self.assertTrue(success.expect.fields["success"])
        self.assertEqual(combinations, {(n, position, target) for n in (1, 2) for position in (0, 1)
                                        for target in ("word_1", "sensitive")})

    def test_check_strength_name_and_membership_on_the_survivor(self):
        listing = model.pair("word_1", "word_1", True).steps[-4]
        expected = listing.expect.fields["rows"]
        rows = [deepcopy(r.fields) for r in reversed(expected.members)]
        check(expected, rows, {})
        self.assertEqual(rows[0]["name"], "sensitive")
        for invalid in (rows[:1], rows[1:] * 2, rows + rows[:1], [dict(rows[0], name="word_1"), rows[1]]):
            with self.assertRaises(Violation):
                check(expected, invalid, {})
        rows[0]["collation"]["strength"] = 2
        with self.assertRaises(Violation):
            check(expected, rows, {})

    def test_inheritance_and_overrides_have_different_observations(self):
        finds = [s for s in model.pair("sensitive", "sensitive", False).steps if s.command == "find"]
        inherited, sensitive, generated, missing, survivor = finds
        self.assertNotIn("collation", inherited.request["opts"])
        pat = inherited.expect.fields["events"][0]["command"]
        with self.assertRaises(Violation):
            check(pat, dict(pat.fields, collation=model.mode("word_1")), {})
        self.assertEqual([len(s.expect.fields["rows"]) for s in finds], [2, 1, 2, 0, 2])
        self.assertEqual(sensitive.request, missing.request)
        self.assertEqual(generated.request, survivor.request)

    def test_local_error_does_not_prove_forward_compatibility(self):
        cases = [s for s in model.forward().steps if "client.collated_forward" in s.rules]
        self.assertEqual(len(cases), 3)
        for call in cases:
            event, = call.expect.fields["events"]
            self.assertEqual(event["command"].fields["collation"], call.request["opts"]["collation"])
            error = call.expect.fields["error"]
            with self.assertRaises(Violation):
                check(error, {"domain": "command", "code": 14, "message": "local"}, {})
