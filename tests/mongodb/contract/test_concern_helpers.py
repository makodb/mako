"""Test omission, overrides and control observations separately."""

from collections import Counter
from copy import deepcopy
import unittest

import contract
from mongo80 import concern_helpers as model, stable_client
from mongo80.terms import Violation, check


def probe(method, mode):
    program = model.program(method, mode)
    step, = [s for s in program.steps if any(r.startswith("client.concern_") for r in s.rules)]
    return step


class ConcernHelpers(unittest.TestCase):
    def test_majority_on_an_ordinary_helper_needs_the_complete_registered_program(self):
        plan = model.program("insert_one", "inherit")
        ordinary, = stable_client.ordinary([plan])
        changed = deepcopy(ordinary)
        changed.steps[0].request["collectionWriteConcern"]["w"] = 1
        with self.assertRaisesRegex(ValueError, "collection concern schedule"):
            contract.validate([changed], contract.rulebook(), "client")

    def test_one_isolated_probe_for_each_method_and_input(self):
        plans = list(stable_client.ordinary(model.clients()))
        self.assertEqual(len({p.name for p in plans}), 112)
        comparisons = Counter()
        for p in plans:
            for s in p.steps:
                if getattr(s, "review", None):
                    comparisons[s.review.rule] += 1
                    self.assertEqual(s.command, s.expect.fields["events"][0]["name"])
        self.assertEqual(comparisons, {"client.concern_cursor_empty": 2, "client.concern_cursor_reset": 2,
                                       "client.concern_count_reset": 2})

    def test_default_omission_and_local_read_are_distinct(self):
        for method in model.READS:
            for mode in ("implicit", "empty_owner", "empty_call", "set_call", "set_owner", "inherit", "replace"):
                first, *more = probe(method, mode).expect.fields["events"]
                cmd = first["command"]
                if mode in ("implicit", "empty_owner", "empty_call"):
                    self.assertIn("readConcern", cmd.absent)
                    with self.assertRaises(Violation):
                        check(cmd, dict(cmd.fields, readConcern={}), {})
                else:
                    expected = "available" if mode == "inherit" else "local"
                    self.assertEqual(cmd.fields["readConcern"], {"level": expected})
                self.assertIn("writeConcern", cmd.absent)
                self.assertEqual(len(more), int(method in ("find", "aggregate")))
                for event in more:
                    self.assertEqual(event["name"], "getMore")
                    self.assertIn("readConcern", event["command"].absent)

    def test_empty_override_has_two_independent_predictions(self):
        for method in model.READS:
            step = probe(method, "reset")
            self.assertEqual(step.request["collectionReadConcern"], "available")
            self.assertEqual(step.request["opts"]["readConcern"], {})
            self.assertEqual(step.expect.fields["events"][0]["command"].fields["readConcern"], {})
            other = step.review.expect.fields
            if method in ("find", "aggregate"):
                self.assertEqual(other["events"], [])
                self.assertFalse(other["success"])
                self.assertTrue(other["error"].fields["invalidArgument"])
                with self.assertRaises(Violation):
                    check(other["error"], {"domain": "server", "invalidArgument": True, "message": "bad"}, {})
            else:
                self.assertTrue(other["success"])
                self.assertEqual(other["count"], 3)
                event, = other["events"]
                self.assertEqual(event["command"].fields["readConcern"], {"level": "available"})

    def test_write_concern_must_survive_an_explicit_one(self):
        for method in model.WRITES:
            for mode in model.modes(False):
                step = probe(method, mode)
                started, = step.expect.fields["events"]
                cmd = started["command"]
                self.assertIn("readConcern", cmd.absent)
                if mode in ("implicit", "empty_owner", "empty_call", "reset"):
                    self.assertIn("writeConcern", cmd.absent)
                else:
                    self.assertEqual(cmd.fields["writeConcern"], {"w": "majority" if mode == "inherit" else 1})
                if "collectionWriteConcern" in step.request:
                    self.assertTrue(step.expect.fields["acknowledged"])
                if mode == "replace":
                    self.assertEqual(step.request["collectionWriteConcern"], {"w": "majority"})
                    self.assertEqual(step.request["opts"]["writeConcern"], {"w": 1})
                end = model.program(method, mode).steps[-1]
                self.assertEqual(end.command, "find")
                self.assertIn("rows", end.expect.fields)
