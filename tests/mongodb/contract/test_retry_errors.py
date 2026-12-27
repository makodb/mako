from copy import deepcopy
import unittest

import contract
import retry_prose
import sources
from mongo80 import retry_errors as model
from mongo80.terms import Long


class StorageError(unittest.TestCase):
    def test_code_and_prefix_are_both_required(self):
        cases = model.STORAGE
        self.assertEqual([c.rewrite for c in cases], [True, True, False, False, False])
        for c in cases:
            plan, ((event, stimulus), (end, _)) = c.compile()
            start, get, write, close = plan.steps
            self.assertTrue(plan.retry_writes)
            self.assertEqual(start.request["api"], "mongoc_client_start_session")
            self.assertEqual(close.request["api"], "mongoc_client_session_destroy")
            self.assertTrue(write.request["useSession"])
            self.assertEqual(write.request["api"], model.WRITE)
            cmd = event["command"].fields
            self.assertEqual(cmd["txnNumber"], Long(1))
            logical = get.expect.fields["lsid"]["id"]
            self.assertEqual(cmd["lsid"]["id"], logical)
            self.assertEqual(end["command"].fields["endSessions"][0]["id"].name, logical.name)
            self.assertEqual(stimulus["errmsg"], c.text)
            expected = write.expect.fields
            self.assertFalse(expected["success"])
            self.assertEqual(expected["error"].fields["domain"], "server")
            msg = model.MESSAGE if c.rewrite else c.text
            self.assertEqual(expected["error"].fields["message"], msg)
            self.assertEqual(expected["error"].fields["code"], c.code)
            self.assertEqual(expected["reply"].fields, {**stimulus, "errmsg": msg})

    def test_legacy_test_never_counts_as_live(self):
        private = contract.driver_cases(contract.rulebook())
        rows = deepcopy(sources.rows("retry_prose"))
        engine, = (r for r in rows if r["requiresMMAPv1"])
        self.assertFalse(engine["links"])
        programs = set(engine["private"]["cases"])
        self.assertEqual(len(programs), 5)
        self.assertTrue(programs <= set(private["suites"]["write-errors"]["cases"]))
        groups = {name: contract.compile_plans(name) for name in
                  ("retry-routers", "retry-members", "retry-sequences", "retry-pool", "retry-cmap")}
        engine["private"]["cases"].pop("retry_storage_code")
        with self.assertRaisesRegex(ValueError, "private storage error"):
            retry_prose.validate(rows, groups, contract.rulebook())
