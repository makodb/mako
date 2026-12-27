from dataclasses import replace
import unittest

import contract
from mongo80 import replica, transaction_defaults as defaults
from mongo80.terms import Bind, Kind, Ref


class TransactionDefaults(unittest.TestCase):
    def test_default_not_inherited(self):
        plans = contract.compile_plans(defaults.SUITE)
        self.assertEqual(plans, [replica.bootstrap(), *defaults.histories()])
        for p, majority in zip(plans[1:], (False, True), strict=True):
            create, insert, commit, read = [s for s in p.steps if s.command]
            self.assertEqual((create.command, insert.command, commit.command, read.command),
                             ("create", "insert", "commitTransaction", "find"))
            self.assertEqual(insert.request["collectionWriteConcern"], {"w": 0})
            self.assertEqual(insert.request["document"], {"n": 1})
            self.assertNotIn("opts", insert.request)
            self.assertTrue(insert.request["useSession"])
            self.assertIs(insert.expect.fields["acknowledged"], False)
            sent = insert.expect.fields["events"][0]["command"]
            self.assertIs(sent.fields["startTransaction"], True)
            self.assertIn("writeConcern", sent.absent)
            self.assertEqual(sent.fields["documents"][0].fields["_id"], Bind(defaults.ID.name, Kind.OBJECT_ID))
            self.assertEqual(insert.expect.fields["reply"].fields["insertedId"], defaults.ID)
            terminal = commit.expect.fields["events"][0]["command"]
            self.assertEqual(terminal.fields["lsid"], sent.fields["lsid"])
            if majority:
                self.assertEqual(terminal.fields["writeConcern"], {"w": "majority"})
            self.assertNotIn("useSession", read.request)
            self.assertEqual(read.expect.fields["rows"], [{"_id": Ref(defaults.ID.name, Kind.OBJECT_ID), "n": 1}])

    def test_sealed_collection_setting_and_readback(self):
        p = defaults.history(False)
        self.assertTrue(defaults.registered(p))
        calls = tuple(replace(s, request={**s.request, "collectionWriteConcern": {"w": 1}})
                      if s.command == "insert" else s for s in p.steps)
        self.assertFalse(defaults.registered(replace(p, steps=calls)))
        self.assertFalse(defaults.registered(replace(p, steps=p.steps[:-1])))
