import unittest

import contract
from mongo80.transaction_catalog import CatalogTransaction, INDEX, OTHER, LEVELS, histories
from mongo80.terms import Long, Unsupported, Violation, check


class CatalogTransactionTests(unittest.TestCase):
    def test_catalog_comparisons_are_limited_to_their_conditions(self):
        reviews = {p.name: {s.review.rule for s in p.steps if s.review}
                   for p in histories()}
        self.assertEqual(reviews["txn-catalog-explicit_commit"], {"txn.catalog_automatic"})
        self.assertEqual(reviews["txn-catalog-existing_collection_commit"], {"txn.catalog_recreate"})
        self.assertFalse(reviews["txn-catalog-existing_index_commit"])
        self.assertFalse(reviews["txn-catalog-implicit_index_abort"])

    def test_preexisting_create_aborts_prior_writes_and_both_terminal_requests(self):
        for commit in (False, True):
            m = CatalogTransaction("existing", existing=True, populated=True)
            m.issue(m.insert(2))
            m.issue({"create": m.coll})
            self.assertTrue(m.server_aborted)
            rejected = m.steps[-1]
            check(rejected.expect, {"ok": 0, "code": 48, "errmsg": "exists"}, {})
            check(rejected.review.expect, {"ok": 1}, {})
            with self.assertRaises(Violation):
                check(rejected.expect, {"ok": 1}, {})
            with self.assertRaises(Unsupported):
                m.issue(m.insert(3))
            plan = m.finish(commit)
            terminal, = [s for s in plan.steps if "txn.catalog_gone" in s.rules]
            self.assertEqual(terminal.command, "commitTransaction" if commit else "abortTransaction")
            check(terminal.expect, {"ok": 0, "code": 251, "errmsg": "aborted"}, {})
            for wrong in ({"ok": 1}, {"ok": 0, "code": 48, "errmsg": "exists"}):
                with self.assertRaises(Violation):
                    check(terminal.expect, wrong, {})
            self.assertEqual(list(m.public.state.data), [1])

    def test_creation_attribution_and_index_count_have_independent_obligations(self):
        m = CatalogTransaction("explicit")
        m.issue({"create": m.coll})
        m.issue(m.index())
        step = m.steps[-1]
        reply = {"ok": 1, "numIndexesAfter": 2, "createdCollectionAutomatically": True}
        check(step.expect, reply, {})
        with self.assertRaises(Violation):
            check(step.review.expect, reply, {})
        check(step.review.expect, {"createdCollectionAutomatically": False}, {})
        for wrong in ({"numIndexesBefore": 2}, {"numIndexesAfter": 1}, {"createdCollectionAutomatically": 1}):
            with self.assertRaises(Violation):
                check(step.expect, {**reply, **wrong}, {})

    def test_preexisting_and_fresh_empty_collections_are_distinct(self):
        for existing in (False, True):
            m = CatalogTransaction("target", existing=existing)
            if not existing:
                m.issue({"create": m.coll})
            m.issue(m.index())
            self.assertEqual(m.rejected, existing)
            self.assertEqual("x_1" in m.private.state.catalog.indexes, not existing)
            self.assertNotIn("x_1", m.public.state.catalog.indexes)
            self.assertIn("txn.catalog_target" if existing else "txn.catalog_build", m.steps[-1].rules)

    def test_existing_index_check_can_run_on_populated_data(self):
        m = CatalogTransaction("check", existing=True, indexed=True, populated=True)
        m.issue(m.index())
        step = m.steps[-1]
        self.assertIn("txn.catalog_noop", step.rules)
        check(step.expect, {"ok": 1}, {})
        check(step.expect, {"ok": 1, "numIndexesAfter": 2, "numIndexesBefore": 2}, {})
        for wrong in ({"numIndexesAfter": 3}, {"numIndexesBefore": 1}, {"createdCollectionAutomatically": True}):
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, **wrong}, {})
        m.issue(m.index(INDEX, OTHER))
        self.assertTrue(m.rejected)
        self.assertNotIn("y_1", m.private.state.catalog.indexes)

    def test_nonempty_target_rejects_the_build_and_preserves_absence(self):
        m = CatalogTransaction("rejected")
        m.issue(m.insert(1))
        m.issue(m.index())
        self.assertTrue(m.rejected)
        with self.assertRaises(Violation):
            check(m.steps[-1].expect, {"ok": 1, "writeErrors": [{"code": 1}]}, {})
        with self.assertRaises(Unsupported):
            m.issue(m.insert(2))
        with self.assertRaises(Unsupported):
            m.finish(True)
        complete = m.finish(False)
        self.assertFalse(m.public.state.catalog.exists)
        self.assertFalse(m.public.state.data)
        end, = [s for s in complete.steps if s.command == "abortTransaction"]
        check(end.expect, {"ok": 1}, {})
        check(end.expect, {"ok": 0, "code": 251, "errmsg": "already aborted"}, {})
        with self.assertRaises(Violation):
            check(end.expect, {"ok": 0, "code": 13, "errmsg": "unauthorized"}, {})

    def test_explicit_and_implicit_creation_use_different_level_rules(self):
        for level in LEVELS:
            for index in (True, False):
                m = CatalogTransaction("level", level)
                m.issue(m.index() if index else {"create": m.coll})
                self.assertEqual(m.rejected, level != "local")
            m = CatalogTransaction("write", level)
            m.issue(m.insert(1))
            self.assertIn("txn.catalog_implicit", m.steps[-1].rules)
            self.assertTrue(m.private.state.catalog.exists)
            m.finish(True)
            self.assertEqual(m.public.state.data[1], {"_id": 1, "x": 1})

    def test_observer_cannot_see_new_index_or_data_until_commit(self):
        for commit in (False, True):
            m = CatalogTransaction("visibility")
            m.issue(m.index())
            built = m.steps[-1]
            with self.assertRaises(Violation):
                check(built.expect, {"ok": 1, "createdCollectionAutomatically": False}, {})
            m.issue(m.insert(1))
            plan = m.finish(commit)
            outside = [s for s in plan.steps if "txn.catalog_external" in s.rules]
            self.assertEqual(sum(s.command == "listIndexes" for s in outside), int(commit))
            before, after = [s for s in outside if s.command == "find"]
            for step, visible in ((before, False), (after, commit)):
                batch = step.expect.fields["cursor"].fields["firstBatch"]
                check(batch, [{"_id": 1, "x": 1}] if visible else [], {})
                with self.assertRaises(Violation):
                    check(batch, [] if visible else [{"_id": 1, "x": 1}], {})
            with self.assertRaises(Unsupported):
                m.finish(commit)

    def test_transaction_fields_do_not_escape_the_session(self):
        for plan in histories():
            statements = [s.request for s in plan.steps if "autocommit" in s.request]
            self.assertEqual(len({s["lsid"]["id"] for s in statements}), 1)
            for i, command in enumerate(statements):
                self.assertIs(command["autocommit"], False)
                self.assertEqual(command["txnNumber"], Long(1))
                self.assertEqual("readConcern" in command, i == 0)
                self.assertEqual("startTransaction" in command, i == 0)
                self.assertEqual("writeConcern" in command, i == len(statements) - 1)
            self.assertTrue(all("lsid" not in s.request for s in plan.steps if "txn.catalog_external" in s.rules))
