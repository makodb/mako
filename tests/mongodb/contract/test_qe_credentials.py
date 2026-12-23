import unittest

from mongo80 import qe_credentials as model
from mongo80.terms import Unsupported, Violation, check
import sources


class CredentialCallbacks(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.programs = {p.name.removeprefix("qe-credentials-"): p for p in model.histories(cls.inputs)}

    def test_credential_delivery_and_failure_effects(self):
        for flow in ("explicit", "auto"):
            for mode in model.MODES:
                with self.subTest(flow=flow, mode=mode):
                    program = self.programs[f"{flow}-{mode}"]
                    step, = [s for s in program.steps if s.request.get("observeCredentials")]
                    want = step.expect.fields
                    ok = mode == "provide"
                    self.assertEqual(want["success"], ok)
                    cred = want["credentials"]
                    self.assertEqual(cred["calls"], int(mode != "absent"))
                    for name in cred:
                        invalid = 2 if name == "calls" else False
                        with self.assertRaises(Violation):
                            check(cred, dict(cred, **{name: invalid}), {})
                    names = [v["name"] for v in want["events"]]
                    if flow == "explicit":
                        self.assertEqual(names, ["insert"] if ok else [])
                        rows = program.steps[-1].expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                        self.assertEqual(len(rows.members), int(ok))
                        if not ok:
                            self.assertIn("id", step.expect.absent)
                            with self.assertRaises(Violation):
                                check(step.expect, dict(want, id=None, message=model.ERROR[mode], error=1729), {})
                    else:
                        self.assertEqual(names, ["find", "find"] if ok else ["find"])
                        self.assertEqual(len(want["rows"]), int(ok))
                        self.assertEqual(program.steps[-1].request["clientSlot"], 1)
                        if not ok:
                            with self.assertRaises(Violation):
                                check(want["events"], [{"name": "find", "command": {"find": model.q.COLL,
                                      "filter": {}}}] * 2, {})
                            with self.assertRaises(Violation):
                                check(want["error"], {"clientEncryptionError": True, "message": ""}, {})

    def test_cache_uses_second_vault_lookup_only_when_expired(self):
        for expire in (0, 1):
            p = self.programs["expiry-" + str(expire)]
            first, wait, second, raw = p.steps[-4:]
            self.assertEqual(wait.request["usec"], 50000)
            self.assertEqual(first.expect.fields["rows"], second.expect.fields["rows"])
            self.assertNotEqual(first.expect.fields["rows"], raw.expect.fields["rows"])
            self.assertEqual(len(first.expect.fields["events"]), 2)
            self.assertEqual(second.expect.fields["events"], first.expect.fields["events"][:1 + expire])
        with self.assertRaises(Unsupported):
            model.auto_case(self.inputs, expire=-1)
        with self.assertRaises(Unsupported):
            model.auto_case(self.inputs, mode="unregistered")
