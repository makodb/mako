from dataclasses import replace
import unittest

import contract
from mongo80 import runner_transactions as catalog
from mongo80.terms import Long, Violation, check


class CatalogTransactions(unittest.TestCase):
    def test_client_rejection_does_not_send_or_consume_the_first_statement(self):
        plan = catalog.histories()[0]
        _, _, _, _, failed, state, active, abort, _ = plan.steps
        self.assertEqual(failed.expect.fields["events"], [])
        self.assertTrue(failed.expect.fields["error"].fields["invalidArgument"])
        self.assertEqual(state.expect.fields["state"], catalog.State.STARTING.value)
        self.assertTrue(active.expect.fields["inTransaction"])
        self.assertEqual(abort.expect.fields["events"], [])

    def test_only_commit_publishes_the_new_catalog(self):
        primary = {"name": "_id_", "key": {"_id": 1}}
        for index in (True, False):
            for commit in (True, False):
                plan = catalog.create(index, commit=commit)
                _, _, _, _, _, _, create, before, terminal, after, _ = plan.steps
                self.assertTrue(create.request["useSession"])
                self.assertEqual(terminal.command, "commitTransaction" if commit else "abortTransaction")
                first = create.expect.fields["events"][0]["command"]
                finish = terminal.expect.fields["events"][0]["command"]
                self.assertTrue(first.fields["startTransaction"])
                self.assertIn("startTransaction", finish.absent)
                for shape in (first, finish):
                    self.assertEqual(shape.fields["lsid"], first.fields["lsid"])
                    self.assertEqual(shape.fields["txnNumber"], Long(1))
                    self.assertIn("writeConcern", shape.absent)
                for step, visible in ((before, False), (after, commit)):
                    self.assertEqual(step.request["clientSlot"], 1)
                    self.assertNotIn("useSession", step.request)
                    if index:
                        pattern = step.expect.fields["rows"]
                        check(pattern, [catalog.INDEX, primary] if visible else [], {})
                        with self.assertRaises(Violation):
                            check(pattern, [primary], {})
                    else:
                        self.assertIs(step.expect.fields["exists"], visible)

    def test_observer_cannot_be_moved_to_the_writer(self):
        plan = catalog.histories()[2]
        step = plan.steps[7]
        changed = replace(step, request={k: v for k, v in step.request.items() if k != "clientSlot"})
        with self.assertRaisesRegex(ValueError, "invalid catalog transaction"):
            contract.validate([replace(plan, steps=(*plan.steps[:7], changed, *plan.steps[8:]))],
                              contract.rulebook(), "client")
