import unittest

import contract
from mongo80.catalog_options import base, definition, enumerate_indexes
from mongo80.terms import Bind, CatalogPage, Contains, Kind, Long, Unsupported, Violation, check


class CatalogOptionsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = {p.name: p for p in contract.compile_plans("index-options")}

    def test_catalog_pages_accept_permutations_but_never_drop_or_repeat(self):
        steps = self.cases["indexes_pages_1"].steps[2:]
        first, middle, last, full = (s.expect.fields["cursor"].fields for s in steps)
        env = {}
        entries = [definition("y", hidden=True), definition("x", unique=True),
                   {"name": "_id_", "key": {"_id": 1}}, definition("z")]
        check(first["firstBatch"], entries[:1], env)
        original = dict(env)
        with self.assertRaises(Violation):
            page = middle["nextBatch"]
            check(CatalogPage(page.label, page.members[::-1], page.offset, page.size), entries[1:2], env)
        for bad in (entries[:1], entries[1:3], [definition("other")], [definition("x")], []):
            with self.assertRaises(Violation):
                check(middle["nextBatch"], bad, env)
            self.assertEqual(env, original)
        check(middle["nextBatch"], entries[1:2], env)
        with self.assertRaises(Violation):
            check(last["nextBatch"], [entries[2], entries[2]], env)
        check(last["nextBatch"], entries[2:][::-1], env)
        check(full["firstBatch"], entries[::-1], env)
        self.assertEqual(last["id"], Long(0))
        self.assertTrue(all(isinstance(k, tuple) and all(type(i) is int for i in v) for k, v in env.items()))

    def test_ambiguous_or_unbound_page_is_invalid(self):
        a = Contains({"name": "a"})
        for members in ((a, a), (Contains({"name": Kind.NONEMPTY}),)):
            with self.assertRaises(Unsupported):
                CatalogPage("p", members, 0, 1)
        b = Contains({"name": "b", "id": Bind("id", Kind.LIVE_CURSOR)})
        with self.assertRaises(ValueError):
            list(contract.handles(CatalogPage("p", (a, b), 0, 1)))
        with self.assertRaises(Violation):
            check(CatalogPage("p", (a, Contains({"name": "b"})), 1, 1), [{"name": "b"}], {})

    def test_catalog_cursors_exhaust_or_can_be_killed(self):
        steps = self.cases["indexes_kill"].steps
        first, kill, stale, full = steps[2:]
        self.assertEqual(first.expect.fields["cursor"].fields["id"].name, kill.request["cursors"][0].name)
        self.assertEqual(kill.request["cursors"][0], stale.request["getMore"])
        self.assertEqual(stale.expect.fields["code"].value, 43)
        self.assertEqual(full.expect.fields["cursor"].fields["firstBatch"].size, 3)

    def test_hidden_index_survives_restart_and_preserves_constraints(self):
        for suffix in ("hidden", "hidden_restart"):
            steps = self.cases["indexes_" + suffix].steps
            self.assertEqual(sum(s.reopen_before for s in steps), int(suffix.endswith("restart")))
            [conflict] = [s for s in steps if "catalog.unique" in s.rules]
            self.assertEqual(conflict.expect.fields["writeErrors"][0].fields["code"].value, 11000)
            hinted = [s for s in steps if s.command == "find" and "hint" in s.request]
            self.assertEqual([s.expect.fields["ok"].value for s in hinted], [0, 0, 1, 1])
            rows = hinted[-1].expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([r["_id"] for r in rows], [2, 3, 4, 10])

    def test_commit_quorum_limited_to_the_modeled_replica_profile(self):
        p = self.cases["indexes_quorum"]
        self.assertEqual(p.profile, "replica")
        self.assertEqual([s.request["commitQuorum"] for s in p.steps if s.command == "createIndexes"],
                         ["votingMembers", "majority", 1, 0])
        for mode, value in (("standalone", 1), ("replica", 2), ("replica", True), ("replica", "tag")):
            m = base("unsupported", mode)
            with self.assertRaises(Unsupported):
                m.issue({"createIndexes": m.collection, "indexes": [definition("x")], "commitQuorum": value})
            self.assertNotIn("by_x", m.state.catalog.indexes)

    def test_listing_domain_guards_do_not_mutate_catalog(self):
        m = base("guards")
        for size in (True, 0, 1, -1):
            with self.assertRaises(Unsupported):
                enumerate_indexes(m, size)
        with self.assertRaises(Unsupported):
            m.issue({"listCollections": 1, "nameOnly": True, "filter": {"name": m.collection},
                     "authorizedCollections": 1})
        self.assertEqual(len(m.steps), 1)
