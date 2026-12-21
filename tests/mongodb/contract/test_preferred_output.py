from dataclasses import replace
import unittest
from urllib.parse import parse_qs, urlparse

import contract
import driver
import run
import sources
from mongo80 import preferred_output as model, replica
from mongo80.terms import Long, Unsupported, Violation, check


class PreferredOutput(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.compile_plans("preferred-outputs")

    def test_owner_uri_and_monitored_preferences(self):
        self.assertEqual(len(self.plans), 4)
        for plan in self.plans:
            params = parse_qs(urlparse(driver.connection_string(27017, plan, None)).query)
            self.assertEqual(params["w"], ["1"])
            self.assertEqual(params["readConcernLevel"], ["local"])
            self.assertNotIn("readPreference", params)
            agg = plan.steps[-2]
            self.assertEqual(agg.request["opts"], {})
            self.assertEqual(agg.request["ownerPreference"], model.PREFERENCE)
            event, = agg.expect.fields["events"]
            cmd = event["command"].fields
            self.assertEqual(cmd["readConcern"], {"level": "local"})
            self.assertEqual(cmd["writeConcern"], {"w": 1})
            expected = cmd["$readPreference"]
            self.assertIs(type(expected["maxStalenessSeconds"]), Long)
            for invalid in (model.PREFERENCE, {"mode": "secondaryPreferred"},
                            {**expected, "mode": "primary"}):
                with self.assertRaises(Violation):
                    check(expected, invalid, {})

    def test_session_output_has_its_own_observed_cache_window(self):
        for plan in self.plans:
            last = plan.steps[-1].expect.fields["rows"]
            if plan.profile == replica.STORE:
                self.assertEqual(run.selected("preferred-outputs", plan.name)[0].name, replica.STORE_INIT)
                self.assertEqual(last, [{"_id": 1}])
            else:
                self.assertEqual(plan.profile, "replica")
                self.assertEqual(last, [{"_id": 2, "x": 22}, {"_id": 3, "x": 33}])
            self.assertEqual(plan.steps[-2].expect.fields["rows"], [])

    def test_unaudited_preferences_and_profiles_are_rejected(self):
        for item in sources.rows("preferred_outputs"):
            with self.assertRaises(Unsupported):
                model.published({**item, "preference": {"mode": "primary"}})
        for plan in self.plans:
            with self.assertRaisesRegex(ValueError, "preference program"):
                contract.validate([replace(plan, write=2)], contract.rulebook(), "client")
            with self.assertRaisesRegex(ValueError, "concern profile"):
                driver.connection_string(27017, replace(plan, profile="standalone"), None)
