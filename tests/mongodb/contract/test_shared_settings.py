import unittest

from mongo80 import shared_settings as settings
from mongo80.terms import Unsupported, Violation, check


class SharedSettings(unittest.TestCase):
    def test_only_registered_option_inputs_and_cleanup(self):
        for args in (("path", False), ("required", 1)):
            with self.assertRaises(Unsupported):
                settings.program(*args)
        self.assertEqual(len({p.name for p in settings.histories()}), 10)
        for pooled in (False, True):
            for case, values in settings.CASES.items():
                plan = settings.program(case, pooled)
                steps = plan.steps
                extra, = [s.request["extra"] for s in steps if "extra" in s.request]
                self.assertEqual(extra, {"mongocryptdBypassSpawn": True, **values})
                self.assertNotIsInstance(extra.get(settings.PATH), str)
                bypass, = [s for s in steps if s.request["api"].endswith("_set_bypass_auto_encryption")]
                self.assertIs(bypass.request["bypassAutoEncryption"], True)
                providers, = [s.request["providers"] for s in steps if "providers" in s.request]
                self.assertEqual(set(providers), {"local"})
                end = len(steps) - (3 if pooled else 2)
                owner = "mongoc_client_pool_" if pooled else "mongoc_client_"
                self.assertEqual(steps[end].request["api"], owner + "enable_auto_encryption")
                self.assertTrue(steps[end - 1].request["api"].endswith("_set_extra"))
                self.assertEqual(steps[end + 1].request["api"], "mongoc_auto_encryption_opts_destroy")
                if pooled:
                    self.assertEqual(steps[-1].request["api"], owner + "destroy")
                self.assertTrue(all(s.expect.fields["success"] for s in steps if s != steps[end]))

    def test_setup_result_requires_correct_error_and_no_dispatch(self):
        for pooled in (True, False):
            for case in settings.CASES:
                plan = settings.program(case, pooled)
                enable, = [s for s in plan.steps if s.request["api"].endswith("_enable_auto_encryption")]
                issue = case in settings.ISSUES
                result = {"success": not issue, "events": []}
                mutations = [{"events": [{"name": "find"}]}, {"success": issue}]
                if issue:
                    result.update(error=1, message=" ".join(settings.ISSUES[case]),
                                  invalidArg=case != "required", sharedMissing=case == "required")
                    mutations += [{"error": 0}, {"sharedMissing": case != "required"},
                                  {"invalidArg": case == "required"}]
                    mutations += [{"message": frag} for frag in settings.ISSUES[case]]
                else:
                    mutations.append({"error": 1})
                check(enable.expect, result, {})
                for delta in mutations:
                    with self.assertRaises(Violation):
                        check(enable.expect, {**result, **delta}, {})
