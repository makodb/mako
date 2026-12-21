from dataclasses import replace
import unittest

import contract
import driver
import sources
from mongo80 import concern_catalog as catalog
from mongo80 import concern_errors as model
from mongo80.terms import Violation, check


def write(plan):
    step, = (s for s in plan.steps if model.INJECT in s.rules)
    return step


class CatalogWriteConcern(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        plans = {p.name: p for p in contract.concern_error_cases()}
        cls.by_method = {r["operation"]: plans[catalog.compile_program(r).name]
                         for r in sources.rows("concern_catalog")}

    def test_rename_changes_storage_and_preserves_the_local_handle(self):
        plan = self.by_method["rename"]
        move = write(plan)
        self.assertEqual(move.expect.fields["name"], move.request["collection"])
        event, = move.expect.fields["events"]
        self.assertEqual(event["database"], "admin")
        self.assertEqual(event["command"].fields["to"], "contract." + move.request["newName"])
        self.assertEqual([s.expect.fields["exists"] for s in plan.steps[-2:]], [False, True])
        with self.assertRaises(Violation):
            check(move.expect.fields["name"], move.request["newName"], {})

    def test_database_drop_is_isolated_from_the_control_collection(self):
        plan = self.by_method["dropDatabase"]
        drop = write(plan)
        self.assertEqual(drop.request["database"], catalog.DISPOSABLE)
        before, after = plan.steps[-2:]
        self.assertEqual([before.request["database"], after.request["database"]], [catalog.DISPOSABLE, "contract"])
        self.assertEqual([before.expect.fields["exists"], after.expect.fields["exists"]], [False, True])
        request = {**drop.request, "database": "contract"}
        bad = replace(plan, steps=tuple(replace(s, request=request) if s is drop else s for s in plan.steps))
        with self.assertRaisesRegex(ValueError, "invalid write concern error program"):
            contract.validate([bad], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "invalid write concern error schedule"):
            driver.observe(None, 1, bad)

    def test_index_changes_survive_concern_errors(self):
        created = self.by_method["createIndex"]
        reply = write(created).expect.fields["reply"]
        self.assertEqual(reply.fields["writeConcernError"], model.ERROR)
        self.assertEqual(reply.fields["numIndexesAfter"].value, 2)
        for name, selector in (("dropIndex", "x_1"), ("dropIndexes", "*")):
            plan = self.by_method[name]
            self.assertEqual(write(plan).request["index"], selector)
            self.assertEqual(catalog.WILDCARD in write(plan).rules, selector == "*")
            self.assertEqual(plan.steps[-1].command, "listIndexes")
            remaining, = plan.steps[-1].expect.fields["rows"].members
            self.assertEqual(remaining.fields["name"], "_id_")

    def test_every_fault_has_a_catalog_read_after_it(self):
        self.assertEqual(len(self.by_method), 7)
        for plan in self.by_method.values():
            step = write(plan)
            self.assertIs(step.expect.fields["success"], False)
            self.assertEqual(step.expect.fields["error"].fields["code"], 79)
            self.assertNotEqual(step, plan.steps[-1])
            self.assertIn(plan.steps[-1].command, ("listCollections", "listIndexes"))
