from copy import deepcopy
import unittest

from mongo80 import apm, qe_connect as model
from mongo80.terms import Unsupported, Violation, check
import sources


class RefusedConnections(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.programs = {p.name.removeprefix("qe-connect-"): p for p in model.histories(cls.inputs)}

    def test_callbacks_are_copied_and_checked(self):
        for flow in ("auto", "explicit"):
            for mode, message in model.MESSAGES.items():
                steps = self.programs[f"{flow}-{mode}"].steps
                names = [s.request["api"] for s in steps if s.request.get("connectOption")]
                self.assertEqual(names, [model.PREFIX + "new_with_user_data",
                                         ("mongoc_auto_encryption_opts_" if flow == "auto"
                                          else "mongoc_client_encryption_opts_") + "set_kms_connect_callback",
                                         model.PREFIX + "destroy"])
                provider, = [s for s in steps if "providers" in s.request]
                self.assertTrue(provider.request["declineConnection"])
                self.assertEqual(provider.request["providers"], {"kmip": {"endpoint": "127.0.0.1:1"}})
                self.assertLess([s.request["api"] for s in steps].index(names[-1]), steps.index(provider))
                step, = [s for s in steps if s.request.get("observeConnection")]
                fields = step.expect.fields
                call, = fields["kmsCalls"]
                self.assertFalse(fields["success"])
                self.assertIn("id", step.expect.absent)
                self.assertEqual(set(apm.getters(step)), set(call))
                self.assertEqual(model.PARAM + "set_error" in call, mode != "silent")
                for key, value in call.items():
                    with self.assertRaises(Violation):
                        check(fields["kmsCalls"], [{**call, key: False if value is True else None}], {})
                for bad in ([], [call, call]):
                    with self.assertRaises(Violation):
                        check(fields["kmsCalls"], bad, {})
                if flow == "auto":
                    self.assertEqual(fields["rows"], [])
                    self.assertEqual([e["name"] for e in fields["events"]], ["find", "find"])
                    check(fields["error"], {"message": message, "streamConnect": True}, {})
                    self.assertEqual([s.request["clientSlot"] for s in steps[-2:]], [1, 1])
                else:
                    self.assertEqual(fields["events"], [])
                    self.assertTrue(fields["streamConnect"])
                    check(fields["message"], message, {})
                keys = steps[-1].expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                self.assertEqual(len(keys.members), int(flow == "auto"))

    def test_endpoint_cannot_come_from_the_application_or_key(self):
        data = deepcopy(self.inputs[0]["classicProviders"])
        data["keys"]["kmip"]["masterKey"]["endpoint"] = "localhost:1234"
        with self.assertRaises(Unsupported):
            model.automatic("detail", None, data)
        with self.assertRaises(Unsupported):
            list(model.configure(None, "open", False))
