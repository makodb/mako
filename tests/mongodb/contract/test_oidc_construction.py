"""URI construction and closed observations need no resolver, identity or server traffic."""

from contextlib import redirect_stdout
from copy import deepcopy
from dataclasses import replace
from io import StringIO
from unittest.mock import patch
import unittest

import driver
import oidc_human_target as target
import run
import sources
from mongo80 import dns_srv, oidc_human as human
from mongo80.terms import Violation, check


class ConstructionTests(unittest.TestCase):
    def test_exact_human_input_and_one_property_control(self):
        blocked, accepted = map(human.history, human.CONSTRUCTORS)
        row, = (r for r in sources.rows("oidc_prose") if r["flow"] == "human" and r["case"] == "1.7")
        self.assertEqual(row["histories"], [human.history(k).name for k in ("1.7", "1.7b", *human.CONSTRUCTORS)])
        left, right = blocked.steps[0], accepted.steps[0]
        self.assertEqual(left.request["uri"], right.request["uri"] + human.HOSTS)
        self.assertEqual(right.request["uri"], "mongodb+srv://example.com/?authMechanism=MONGODB-OIDC")
        self.assertEqual(left.expect, {"result": "config", "callbacks": 0})
        self.assertEqual(right.expect, {"result": "created", "callbacks": 0})
        for sample in (right.expect, dict(left.expect, callbacks=1)):
            with self.assertRaises(Violation):
                check(left.expect, sample, {})

    def test_registered_request_only_and_fixed_output(self):
        step = human.history("1.7srv").steps[0]
        with patch("handshake_target._isolated", return_value=b'{"result":"created","callbacks":0}') as child:
            with self.assertRaises(ValueError):
                target.observe(1, {**step.request, "uri": human.SRV})
            child.assert_not_called()
            self.assertEqual(target.observe(1, step.request), {"result": "created", "callbacks": 0})
            self.assertEqual(child.call_args.args[1], {})
            for value in (b'{"result":"created","callbacks":false}', b'{"result":"unknown","callbacks":0}',
                          b'{"result":"config","callbacks":0,"extra":"not allowed"}'):
                child.return_value = value
                with self.assertRaisesRegex(ValueError, "invalid construction"):
                    target.observe(1, step.request)

    def test_c_parser_has_the_same_property_in_both_schemes(self):
        programs = list(dns_srv.oidc_inputs())
        self.assertEqual(len(programs), 4)
        for control, denied in zip(programs[::2], programs[1::2], strict=True):
            self.assertEqual([s.request["api"] for s in control.steps], [
                "mongoc_uri_new_with_error", "mongoc_uri_get_auth_mechanism",
                "mongoc_uri_get_auth_source", "mongoc_uri_destroy"])
            self.assertEqual(control.steps[2].expect.fields["value"], "$external")
            step, = denied.steps
            self.assertEqual(step.request["uri"], control.steps[0].request["uri"] + human.HOSTS)
            self.assertFalse(step.expect.fields["success"])
            self.assertTrue(step.expect.fields["invalidArgument"])
            altered = deepcopy(denied)
            altered.steps[0].request["uri"] += "x"
            with patch.object(driver, "_invoke_direct") as invoke:
                with self.assertRaisesRegex(ValueError, "unregistered"):
                    driver.invoke_dns_srv("driver", altered)
                invoke.assert_not_called()

    def test_fixed_diagnostics_require_every_other_field(self):
        for key in ("1.7", "1.7b", "1.7srv"):
            plan = human.history(key)
            step, = plan.steps
            diff = {"result": "created"} if key == "1.7srv" else {"results": ["created"]}
            sample = {**step.expect, **diff}
            with self.assertRaises(target.CreatedClient):
                target.construction_difference(plan, sample)
            for invalid in (dict(sample, extra="value"), dict(sample, callbacks=True), step.expect):
                target.construction_difference(plan, invalid)
            target.construction_difference(replace(plan, name="other"), sample)
            other = dict(step.expect, results=["unconfirmed"])
            if key == "1.7":
                with self.assertRaises(target.UnconfirmedSetting):
                    target.construction_difference(plan, other)
            else:
                target.construction_difference(plan, other)

    def test_no_client_message_or_payload_reaches_failure_text(self):
        plan = human.history("1.7")
        for cls, phrase in ((target.CreatedClient, "construction succeeded"),
                            (target.UnconfirmedSetting, "without identifying"), (Violation, "payload withheld")):
            reports, output = [], StringIO()
            with redirect_stdout(output):
                run.record_failure("mongodb", reports, plan, 1, plan.steps[0], cls("never echo"))
            self.assertIn(phrase, reports[0]["reason"])
            self.assertNotIn("never echo", str(reports) + output.getvalue())
