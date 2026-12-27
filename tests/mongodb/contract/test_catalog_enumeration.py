from copy import deepcopy
from dataclasses import replace
import unittest

import enumeration_target
import run
from mongo80 import catalog_enumeration as model, replica, server_routers, voters
from mongo80.terms import Violation, check


class CatalogEnumeration(unittest.TestCase):
    def test_only_registered_distinct_programs_share_setup(self):
        plans = model.registered()
        groups = dict(run.deployments([voters.bootstrap(), server_routers.bootstrap(), *plans]))
        self.assertEqual(len(plans), 32)
        self.assertEqual(len(groups), 3)
        for profile, group in groups.items():
            offset = int(profile in (replica.VOTERS, server_routers.PROFILE))
            self.assertEqual(group[offset:], [p for p in plans if p.profile == profile])
            for p in group[offset:]:
                self.assertTrue(enumeration_target.uri(27118, p, None))
                self.assertTrue(list(run.private_catalogs(p)))
        plan = model.program("standalone", "databases")
        with self.assertRaisesRegex(ValueError, "shared private database"):
            list(run.deployments([plan, plan]))
        with self.assertRaisesRegex(ValueError, "unregistered"):
            list(run.deployments([replace(plan, index=1234)]))

    @staticmethod
    def observed(step, **reply):
        req = step.request
        db = step.command == "listDatabases"
        cmd = {"listDatabases": 1} if db else {"listIndexes": req["collection"], "cursor": {}}
        if "names" in reply:
            cmd["nameOnly"] = True
        event = {"name": step.command, "database": "admin" if db else req["database"],
                 "server": 1, "host": "localhost:27118", "command": {**cmd, **req["opts"]}}
        return enumeration_target.project({"success": True, "events": [event], **reply}, 27118)

    def test_index_descriptions_and_names_are_exact(self):
        step, = model.program("primary", "indexes").steps
        rows = [{"name": "_id_", "key": {"_id": 1}, "v": 2},
                *({**x, "v": 2} for x in step.request["indexes"])]
        names = [r["name"] for r in rows]
        obs = self.observed(step, rows=rows[::-1], indexNames=names)
        check(step.expect, obs, {})
        for i, change in ((0, {"ns": "old.index"}), (2, {"key": {"dob": -1, "name": 1}}),
                          (3, {"unique": False}), (1, {"name": "_id_"})):
            bad = deepcopy(rows)
            bad[i].update(change)
            with self.assertRaises(Violation):
                check(step.expect, {**obs, "rows": bad}, {})
        with self.assertRaises(Violation):
            check(step.expect, {**obs, "indexNames": [*names, names[0]]}, {})
        missing, = model.program("secondary", "missing").steps
        check(missing.expect, self.observed(missing, rows=[], indexNames=[]), {})
        with self.assertRaises(Violation):
            check(missing.expect, self.observed(missing, rows=rows, indexNames=names), {})

    def test_relation_preserves_the_prior_inventory(self):
        step, = model.program("secondary", "names").steps
        db, other = (step.request[x] for x in ("database", "newDatabase"))
        before = ["local", "earlier"]
        after = [other, *before, db]

        def verify(prior, names):
            check(step.expect, enumeration_target.inventory(self.observed(step, names=names), prior), {})

        verify(before, after)
        for bad in (after[:-1], after[1:], [other, db], after + [db], after + ["foreign"]):
            with self.assertRaises(Violation):
                verify(before, bad)
        for bad in (before * 2, before + [other], before + [db]):
            with self.assertRaises(Violation):
                verify(bad, after)

    def test_router_details_and_nonempty_seed(self):
        step, = model.program("mongos", "databases").steps
        before = ["admin"]
        rows = [{"name": name, "empty": False, "sizeOnDisk": 9, "shards": {"one": 9}}
                for name in [*before, step.request["database"], step.request["newDatabase"]]]

        def verify(items):
            check(step.expect, enumeration_target.inventory(self.observed(step, rows=items), before), {})

        verify(rows)
        for change in ({"empty": True}, {"empty": 0}, {"shards": {}}, {"shards": {"one": -7}},
                       {"sizeOnDisk": -1}, {"name": "local"}):
            with self.assertRaises(Violation):
                verify([*rows[:-1], {**rows[-1], **change}])
        before.append("local")
        with self.assertRaises(Violation):
            verify([*rows, {**rows[0], "name": "local"}])
