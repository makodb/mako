from itertools import product
import unittest

import matrix
import sources
from mongo80 import api_continuations as api, certificate_users, concern_rejections, stable
from mongo80.terms import Long, Violation, check


def flags(step):
    return {k: step.request[k] for k in stable.API_KEYS if k in step.request}


class ApiContinuations(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.catalog = sources.rows("stable")
        cls.allowed = {r["symbol"] for r in cls.catalog if r["role"] == "dbcommand" and r["v1"]}

    def test_settings_retain_omission(self):
        observed = list(api.settings())
        self.assertEqual(len(observed), 10)
        self.assertEqual(len({tuple(sorted(p.items())) for p in observed}), 10)
        for flag in stable.API_KEYS[1:]:
            self.assertIn({"apiVersion": "1", flag: False}, observed)
            self.assertIn({"apiVersion": "1", flag: True}, observed)
        self.assertIn({}, observed)
        self.assertIn({"apiVersion": "1"}, observed)

    def test_every_cursor_pair_and_no_dangling_handle(self):
        for first, later in product(api.settings(), repeat=2):
            _, initial, more, *cleanup = api.cursor(first, later, self.catalog, "test").steps
            self.assertEqual((flags(initial), flags(more)), (first, later))
            if first == later:
                self.assertEqual(more.expect.fields["cursor"].fields["id"], Long(0))
                self.assertFalse(cleanup)
                continue
            self.assertEqual(more.expect.fields["codeName"], "APIMismatchError")
            end, = cleanup
            self.assertEqual(flags(end), first)
            ref = more.request["getMore"]
            self.assertEqual(end.request["cursors"], [ref])
            reply = dict(ok=1, cursorsNotFound=[], cursorsAlive=[], cursorsKilled=[], cursorsUnknown=[])
            for key in ("cursorsKilled", "cursorsNotFound"):
                check(end.expect, {**reply, key: [Long(91)]}, {ref.name: Long(91)})
            for wrong in [{}, {"cursorsKilled": [Long(92)]}, {"cursorsAlive": [Long(91)]},
                          {"cursorsNotFound": [Long(91)], "cursorsKilled": [Long(91)]}]:
                with self.assertRaises(Violation):
                    check(end.expect, {**reply, **wrong}, {ref.name: Long(91)})

    def test_transaction_start_statement_and_outcome(self):
        for first, later, commit in product(api.settings(), api.settings(), (False, True)):
            plan = api.transaction(first, later, commit, "test")
            _, _, start, insert, end, *cleanup, read, release = plan.steps
            self.assertEqual(flags(start), first)
            self.assertEqual(flags(insert), later)
            self.assertEqual(flags(end), later)
            self.assertEqual(end.command, "commitTransaction" if commit else "abortTransaction")
            self.assertEqual(release.command, "endSessions")
            for s in (insert, end, *cleanup):
                for field in ("lsid", "txnNumber", "autocommit"):
                    self.assertEqual(s.request[field], start.request[field])
                self.assertNotIn("startTransaction", s.request)
            expected = [0, 1, 2] if commit and first == later else [0]
            batch = read.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(batch, [{"_id": n} for n in expected])
            if first == later:
                self.assertFalse(cleanup)
                for s in (start, insert, end):
                    self.assertEqual(matrix.outcome(s.expect), "ok")
            else:
                for s in (insert, end):
                    check(s.expect, {"ok": 0, "code": 347, "codeName": "APIMismatchError", "errmsg": "params"}, {})
                    with self.assertRaises(Violation):
                        check(s.expect, {"ok": 0, "code": 323, "codeName": "APIStrictError", "errmsg": "strict"}, {})
                abort, = cleanup
                self.assertEqual(abort.command, "abortTransaction")
                self.assertEqual(flags(abort), first)
                with self.assertRaises(Violation):
                    check(abort.expect, {"ok": 0, "code": 347, "errmsg": "mismatch"}, {})

    def test_unlisted_command_is_checked_independently_of_concern(self):
        commands = set()
        for base in concern_rejections.histories():
            plan = api.paired(base, self.allowed)
            for i, s in enumerate(plan.steps):
                if "api.strict" not in s.rules:
                    continue
                commands.add(s.command)
                self.assertNotIn(s.command, self.allowed)
                self.assertNotIn("writeConcern", s.request)
                wc, control = plan.steps[i + 1:i + 3]
                self.assertEqual(s.request, {**control.request, **stable.STRICT})
                self.assertNotIn("apiVersion", wc.request)
                self.assertEqual(wc.expect.fields["code"].value, 72)
                self.assertEqual(s.expect.fields["code"].value, 323)
        self.assertLessEqual({"startSession", "serverStatus", "rolesInfo", "usersInfo", "killSessions"}, commands)

    def test_certificate_login_checks_state_before_and_after_each_attempt(self):
        before, rejected, still, base, who, _, out, admitted, identity, _, final = certificate_users.versioned().steps
        self.assertTrue(all(s == before for s in (still, out, final)))
        self.assertEqual(rejected.request, {**base.request, "writeConcern": {"w": 1}})
        self.assertEqual(admitted.request, {**base.request, **stable.STRICT})
        self.assertEqual(admitted.expect, base.expect)
        self.assertEqual(who, identity)
        self.assertNotEqual(identity.expect, before.expect)
