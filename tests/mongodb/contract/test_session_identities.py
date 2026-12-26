"""The live profile has one identity. Legacy multi-user requirements are conditional."""

import json
import unittest

from mongo80 import session_identities as model
from mongo80.terms import Unsupported, Violation, check
import identity_target as target


class IdentitySnapshots(unittest.TestCase):
    def test_optional_multi_user_policy(self):
        for n in (0, 1):
            self.assertEqual(model.session_policy(n, explicit=True), "eligible")
            self.assertEqual(model.session_policy(n, explicit=False, owner_matches=False), "prevent-or-error")
        for n in (2, 3):
            self.assertEqual(model.session_policy(n, explicit=True),
                             "Cannot call startSession when multiple users are authenticated.")
            self.assertEqual(model.session_policy(n, explicit=False), "omit")
        with self.assertRaises(Unsupported):
            model.session_policy(True, explicit=True)

    def test_optional_negotiation(self):
        self.assertEqual(model.negotiation((False, False, True), True), [1])
        self.assertEqual(model.negotiation((False, False, True), False), [0, 1])
        self.assertEqual(model.negotiation((True, False), False), [1])
        self.assertEqual(model.negotiation((), False), [])
        for request in (((), True), ((True, False), True), ((1,), False)):
            with self.assertRaises(Unsupported):
                model.negotiation(*request)

    def test_single_identity_is_stable(self):
        for plan in model.histories():
            step, = plan.steps
            self.assertTrue(all(len(group) == 1 for group in step.expect.fields["users"]))
            sample = json.loads(json.dumps(step.expect.fields, sort_keys=True))
            row = {"history": plan.name, "sample": sample}
            target.summarize([row], [plan], [(plan.name, 0, None)])
            for patch in ({"foreignCalls": 1}, {"sessionCalls": 0}, {"invalidSession": False},
                          {"discovery": 1}, {"uriOwners": sample["uriOwners"][::-1]}):
                with self.assertRaises(Violation):
                    check(step.expect, dict(sample, **patch), {})

    def test_observation_rejects_unexpected_fields(self):
        step, = model.history("lazy").steps
        for patch in ({"other": "unexpected"}, {"discovery": True}, {"calls": 0},
                      {"users": [[{"user": "unregistered", "db": "admin"}]]},
                      {"uriOwners": ["one"]}, {"authenticated": {}}):
            with self.assertRaises(ValueError):
                target.validate(step, dict(step.expect.fields, **patch), False)
