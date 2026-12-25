"""Keep local parse failures separate from refused loopback connections."""

import unittest

import contract
from mongo80 import apm, key_vault as v, kms, kms_master as m, qe_connect
from mongo80.terms import Violation, check
import published_kms


class MasterKeyTests(unittest.TestCase):
    def test_token_fixtures_always_install_the_refusal_and_check_the_vault(self):
        plans = m.token_histories()
        self.assertEqual(len({h.name for h in plans}), 42)
        for plan in plans:
            config, = [s for s in plan.steps if "providers" in s.request]
            attempt = plan.steps[-4]
            provider = attempt.request["provider"]
            self.assertIn(provider, m.TOKEN_PROVIDERS)
            self.assertEqual(config.request["providers"], {provider: {"accessToken": "fixture-accessToken"}})
            self.assertTrue(config.request["declineToken"])
            i = plan.steps.index(config)
            self.assertEqual([s.request["api"] for s in plan.steps[i-3:i]], [
                qe_connect.PREFIX + "new_with_user_data", v.PREFIX + "opts_set_kms_connect_callback",
                qe_connect.PREFIX + "destroy"])
            self.assertFalse(attempt.expect.fields["success"])
            self.assertEqual(attempt.expect.fields["events"], [])
            self.assertIn("id", attempt.expect.absent)
            final = plan.steps[-1]
            self.assertNotIn("clientSlot", final.request)
            self.assertEqual(final.request["command"], {"find": v.COLL, "filter": {}, **v.RC})
            self.assertEqual(final.expect.fields["reply"].fields["cursor"].fields["firstBatch"], [])
        with self.assertRaises(ValueError):
            list(m.token_cases("azure:other"))

    def test_token_master_fields_and_retry_counts(self):
        refused = set()
        for h in m.token_histories():
            attempt, master = h.steps[-4], h.steps[-5].request["masterKey"]
            name = attempt.request["provider"]
            provider = name.partition(":")[0]
            endpoint = "keyVaultEndpoint" if provider == "azure" else "endpoint"
            if provider == "gcp":
                self.assertIn(endpoint, master)
            if type(master.get(endpoint)) is str:
                self.assertEqual(master[endpoint], "127.0.0.1:1")
            calls = attempt.expect.fields["kmsCalls"]
            if calls:
                refused.add((name, "keyVersion" in master))
                self.assertEqual(kms.master(name, master), {"provider": name, **master})
                self.assertEqual(len(calls), 4)
                self.assertEqual(set(apm.getters(attempt)), set(calls[0]))
                for call in calls:
                    self.assertEqual(call[qe_connect.PARAM + "get_port"], 1)
                    self.assertEqual(call[qe_connect.PARAM + "get_host"], "127.0.0.1")
            else:
                with self.assertRaises(ValueError):
                    kms.master(name, master)
            result = dict(success=False, events=[], kmsCalls=calls, error=1, clientEncryptionError=not calls,
                          streamConnect=bool(calls), message="declined by fixture")
            check(attempt.expect, result, {})
            for change in ({"kmsCalls": calls[:1] if calls else [{}]}, {"id": None},
                           {"streamConnect": not calls}, {"events": [{}]}):
                with self.assertRaises(Violation):
                    check(attempt.expect, {**result, **change}, {})
        self.assertEqual(refused, {(p, present) for p in m.TOKEN_PROVIDERS for present in (False, True)})

    def test_provider_and_order(self):
        programs = m.histories()
        self.assertEqual(len({h.name for h in programs}), 16)
        for h in programs:
            opts, = [s for s in h.steps if "providers" in s.request]
            install = [s.request["api"] for s in h.steps[h.steps.index(opts)-3:h.steps.index(opts)]]
            self.assertEqual(install, [qe_connect.PREFIX + "new_with_user_data",
                                       v.PREFIX + "opts_set_kms_connect_callback", qe_connect.PREFIX + "destroy"])
            self.assertTrue(opts.request["declineAWS"])
            op = h.steps[-4]
            name = op.request["provider"]
            self.assertIn(name, ("aws", "aws:name1"))
            self.assertEqual(opts.request["providers"], {name: {"accessKeyId": "fixture-accessKeyId",
                                                               "secretAccessKey": "fixture-secretAccessKey"}})
            self.assertEqual(op.expect.fields["events"], [])
            self.assertIn("id", op.expect.absent)
            self.assertFalse(op.expect.fields["success"])
            final = h.steps[-1]
            self.assertNotIn("clientSlot", final.request)
            self.assertEqual(final.request["command"], {"find": v.COLL, "filter": {}, **v.RC})
            self.assertEqual(final.expect.fields["reply"].fields["cursor"].fields["firstBatch"], [])
        with self.assertRaises(ValueError):
            m.program("aws:any", "complete")
        with self.assertRaises(ValueError):
            m.program("aws", "external")

    def test_parse_error_has_no_transport(self):
        for case in m.INVALID:
            plan = m.program("aws", case)
            with self.assertRaises(ValueError):
                kms.master("aws", plan.steps[-5].request["masterKey"])
            call = plan.steps[-4]
            result = dict(success=False, events=[], kmsCalls=[], error=1, clientEncryptionError=True, streamConnect=False)
            check(call.expect, result, {})
            for wrong in ({"kmsCalls": [{}]}, {"events": [{}]}, {"streamConnect": True}, {"clientEncryptionError": False},
                          {"success": True}, {"id": None}):
                with self.assertRaises(Violation):
                    check(call.expect, {**result, **wrong}, {})

    def test_attempts(self):
        for case in m.DECLINED:
            plan = m.program("aws:name1", case)
            self.assertEqual(plan.steps[-5].request["masterKey"]["endpoint"], "127.0.0.1:1")
            call = plan.steps[-4]
            calls = call.expect.fields["kmsCalls"]
            self.assertEqual(len(calls), 4)
            self.assertEqual(set(apm.getters(call)), set(calls[0]))
            result = dict(success=False, events=[], kmsCalls=calls, error=1, clientEncryptionError=False,
                          streamConnect=True, message="declined by fixture")
            check(call.expect, result, {})
            for wrong in (calls[:-1], [*calls, calls[0]], [*calls[:-1], {**calls[-1], qe_connect.PARAM + "get_port": 2}]):
                with self.assertRaises(Violation):
                    check(call.expect, {**result, "kmsCalls": wrong}, {})

    def test_published_inputs_remain_gated(self):
        rows = [r for r in published_kms.cases(None) if r["suite"].endswith(published_kms.INVALID + ".json")]
        empty, _, region = rows
        for row, case in ((empty, "empty"), (region, "region-text")):
            plan = m.program("aws", case)
            self.assertEqual(row["explicitHistory"], plan.name)
            self.assertEqual(row["requires"], ["clientSideEncryption", "aws"])
            self.assertEqual(row["expectEvents"][0]["events"], [])
            original = row["operations"][0]["arguments"]["opts"]["masterKey"]
            shaped = plan.steps[-5].request["masterKey"]
            if case == "empty":
                self.assertEqual(original, shaped)
            else:
                self.assertEqual(shaped["region"], original["region"])
                self.assertNotIn(original["key"], repr(plan))
                self.assertNotIn("endpoint", original)
