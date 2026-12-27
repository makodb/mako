import unittest

import contract
from mongo80 import uri_names, uri_settings
from mongo80.terms import Violation, check


class UriNameDiagnostics(unittest.TestCase):
    def setUp(self):
        self.plans = {p.name.removeprefix("uri_settings_"): p for p in contract.local_cases()[uri_settings.SUITE]}

    def test_error_messages_and_logs_exclude_the_synthetic_source(self):
        for case in ("literal", "escaped"):
            step, = self.plans["source_" + case].steps
            message = 'database name invalid: contains "."'
            reply = {"events": [], "success": False, "hasError": True, "message": message,
                     "invalidArgument": True, "diagnostics": []}
            check(step.expect, reply, {})
            for changed in ({"message": message + uri_names.MARK}, {"message": "bad database"},
                            {"invalidArgument": False}, {"diagnostics": [{"level": "error", "text": message}]}):
                with self.assertRaises(Violation):
                    check(step.expect, {**reply, **changed}, {})
            logged, = self.plans["warning_" + case].steps
            self.assertEqual(step.request["uri"], logged.request["uri"])
            event = {"level": "warning", "text": message}
            result = {"events": [], "success": False, "warned": True, "diagnostics": [event]}
            check(logged.expect, result, {})
            for records in ([], [{**event, "level": "error"}], [{**event, "text": uri_names.MARK + message}],
                            [event, {"level": "other", "text": uri_names.MARK}]):
                with self.assertRaises(Violation):
                    check(logged.expect, {**result, "diagnostics": records}, {})

    def test_setter_clears_diagnostics_and_preserves_defaults(self):
        for key, initial, value in (("database", None, "db"), ("auth_source", "admin", "$external")):
            _, bad, before, good, after, _ = self.plans["set_" + key].steps
            self.assertTrue(bad.request[uri_names.DIAG])
            self.assertEqual(bad.expect.fields["diagnostics"][0]["level"], "error")
            self.assertEqual(before.expect.fields["value"], initial)
            self.assertTrue(good.request[uri_names.DIAG])
            self.assertEqual(good.expect.fields["diagnostics"], [])
            self.assertEqual(after.expect.fields["value"], value)

    def test_distinguish_decoded_nul_from_a_period(self):
        dot, = self.plans["path_escaped"].steps
        nul, = self.plans["path_zero"].steps
        for step, other in ((dot, nul), (nul, dot)):
            fields = step.expect.fields
            reason, = fields["message"].fragments
            wrong, = other.expect.fields["message"].fragments
            check(step.expect, {**fields, "message": reason}, {})
            with self.assertRaises(Violation):
                check(step.expect, {**fields, "message": wrong}, {})
