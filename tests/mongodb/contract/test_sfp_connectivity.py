from dataclasses import replace
import unittest
from unittest.mock import Mock

import balance_proxy
import run
import sfp_target
from mongo80 import sfp_connectivity as model
from mongo80.terms import Unsupported, Violation, check


class SFPConnectivity(unittest.TestCase):
    def test_variations_and_components(self):
        plans = model.histories()
        self.assertEqual(len({p.name for p in plans}), 7)
        self.assertEqual([(p.profile, [p]) for p in plans], list(run.deployments(plans)))
        for p in plans:
            step, = p.steps
            req, expected = step.request, step.expect
            authenticated = req["method"] != model.ANON
            count = 4 if authenticated else 2
            self.assertEqual(expected["commands"], req["commands"])
            self.assertEqual(expected["databases"], ["admin"] * 2 + [model.DB] * (count - 2))
            self.assertEqual(expected["versions"], ["1" if req["variant"] == "api" else "absent"] * count)
            self.assertEqual(expected["compressed"], req["variant"] == "zlib")
            self.assertEqual("found" in expected, authenticated)
            self.assertEqual("inserted" in expected, authenticated)
            self.assertEqual(expected["users"], int(authenticated))
            self.assertEqual("clean" in expected, authenticated)
            self.assertNotIn("password", req)
            self.assertNotIn("uri", req)
        with self.assertRaises(Unsupported):
            model.program(model.ANON, "api")

    def test_local_placement_and_no_injected_endpoint(self):
        plan = model.program(model.X509, "baseline")
        step, = plan.steps
        for delta in ({"port": 7000}, {"uri": "unknown"}, {"method": model.SCRAM}):
            bad = replace(plan, steps=(replace(step, request={**step.request, **delta}),))
            with self.assertRaises(ValueError):
                list(run.deployments([bad]))
        for members, dns in (((1, 2), False), ((27050, 27051), True), ((-1,), False)):
            with self.assertRaises(ValueError), balance_proxy.listener(members, dns_fixture=dns, passthrough=True):
                self.fail("unregistered relay")

    def test_teardown_after_success_and_client_error(self):
        db = Mock()
        with sfp_target.temporary_collection(db) as first:
            self.assertRegex(first, r"^sfp_test_[a-f0-9]{24}$")
        db.drop_collection.assert_called_once_with(first)
        db.reset_mock()
        with self.assertRaisesRegex(RuntimeError, "client failure"):
            with sfp_target.temporary_collection(db) as second:
                raise RuntimeError("client failure")
        self.assertNotEqual(first, second)
        db.drop_collection.assert_called_once_with(second)

    def test_replay_enforces_identity_variation_and_all_postconditions(self):
        for plan in model.histories():
            step, = plan.steps
            observed = [(plan.name, plan.profile, 1)]
            record = {"history": plan.name, "sample": step.expect}
            self.assertEqual(sfp_target.summarize([record], [plan], observed), [record])
            for key, value in step.expect.items():
                altered = {**step.expect, key: (not value if type(value) is bool
                                                else 1 - value if key == "users" else value[:-1])}
                with self.assertRaises(Violation):
                    check(step.expect, altered, {})
                with self.assertRaises(ValueError):
                    sfp_target.summarize([{**record, "sample": altered}], [plan], observed)
            with self.assertRaises(ValueError):
                sfp_target.summarize([], [plan], [])
            for extra in ({"login": "x"}, {"users": True}, {"commands": ["unreviewed"]}):
                with self.assertRaises(ValueError):
                    sfp_target.validate(step, {**step.expect, **extra}, False)
