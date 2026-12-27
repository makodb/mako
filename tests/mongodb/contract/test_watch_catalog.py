from copy import deepcopy
import unittest

import contract
import driver
import sources
import unified
from mongo80 import watch_catalog as model, watch_changes
from mongo80.terms import Bind, IfPresent, Kind, Long, Unsupported, Violation, check


class CatalogWatches(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {(r["suite"], r["testIndex"]): r for r in sources.rows("watch_catalog")}
        cls.programs = {k: model.compile_program(row)[0] for k, row in cls.rows.items()}

    def events(self, suite, index):
        return [s.expect.fields["event"].fields for s in self.programs[suite, index].steps
                if "event" in s.expect.fields]

    def test_setup_preserves_native_failures_and_only_admits_namespace_not_found(self):
        step, = [s for s in self.programs["", 6].steps if model.CLEAN in s.rules]
        native = step.expect.fields["native"]
        issue = {"code": 26, "domain": "server", "message": "missing"}
        check(native, {"success": False, "error": issue}, {})
        check(native, {"success": True}, {})
        for altered in ({"code": 13}, {"domain": "other"}):
            with self.assertRaises(Violation):
                check(native, {"success": False, "error": {**issue, **altered}}, {})
        self.assertFalse(any(model.CLEAN in s.rules for s in self.programs["", 21].steps))

    def test_rename_displaces_only_the_destination_and_preserves_original_identity(self):
        plan = self.programs[watch_changes.EXPANDED, 2]
        insert, index, rename, terminal = self.events(watch_changes.EXPANDED, 2)
        self.assertEqual([e["operationType"] for e in (insert, index, rename, terminal)],
                         ["insert", "createIndexes", "rename", "invalidate"])
        self.assertEqual(insert["collectionUUID"], model.ORIGINAL)
        self.assertEqual(index["collectionUUID"], model.ORIGINAL)
        self.assertEqual(rename["collectionUUID"], IfPresent(model.ORIGINAL))
        self.assertEqual(rename["operationDescription"], {"to": rename["to"], "dropTarget": model.TARGET})
        self.assertEqual(plan.steps[-2].expect.fields["rows"], [])
        dest, = plan.steps[-1].expect.fields["rows"]
        self.assertEqual(dest.fields["info"].fields["uuid"], model.ORIGINAL)
        self.assertEqual(dest.fields["name"], rename["to"]["coll"])
        self.assertEqual([s.request.get("clientSlot") for s in self.programs["", 20].steps
                          if model.RENAME in s.rules], [1])

    def test_buffered_invalidate_uses_the_actual_last_batch_and_cannot_leave_a_live_cursor(self):
        plan = self.programs["", 21]
        before, last = [s for s in plan.steps if "watchUntilInvalidation" in s.request]
        expected = last.expect.fields
        batch = {"id": Long(0), "ns": expected["terminalBatch"].fields["ns"],
                 "count": 2, "postBatchResumeToken": {"p": 1}}
        actual = [{"batches": [batch], "continuations": [{}]}, {"batches": [], "continuations": []}]
        driver.catalog_batches(actual)
        self.assertEqual(actual[1]["received"], 2)
        self.assertEqual(actual[1]["previousBatches"], [])
        check(expected["terminalBatch"], actual[1]["terminalBatch"], {})
        with self.assertRaises(Violation):
            check(expected["terminalBatch"], {**batch, "id": Long(17)}, {})
        with self.assertRaisesRegex(ValueError, "unmatched"):
            driver.catalog_batches([{"batches": [batch], "continuations": []}])
        self.assertEqual(before.expect.fields["event"].fields["operationType"], "drop")

    def test_database_watch_preserves_view_distinction(self):
        view, = self.events(watch_changes.EXPANDED, 6)
        ordinary, = self.events(watch_changes.EXPANDED, 5)
        self.assertNotIn("collectionUUID", view)
        self.assertEqual(view["nsType"], IfPresent("view"))
        self.assertEqual(ordinary["collectionUUID"], model.TARGET)
        first = self.programs[watch_changes.EXPANDED, 6].steps[1].expect.fields["rows"][0]
        self.assertEqual(first.fields["info"].fields["uuid"], Bind("original", Kind.UUID, fresh=True))

    def test_sharded_source_requires_a_router_and_checks_the_post_command_identity(self):
        plan = self.programs[watch_changes.EXPANDED, 8]
        self.assertEqual(plan.profile, "router")
        audit = next(r for r in sources.rows("unified") if r.get("history") == plan.name)
        unified.validate_links([audit], {plan.name: plan.profile}, {})
        for invalid in ("replica", "two-routers", "standalone"):
            with self.assertRaisesRegex(ValueError, "invalid unified profile"):
                unified.validate_links([audit], {plan.name: invalid}, {})
        watch, = [s for s in plan.steps if s.command == "aggregate"]
        admin, = [s for s in plan.steps if s.command == "shardCollection"]
        self.assertEqual(admin.request["database"], "admin")
        self.assertEqual(admin.request["collection"], watch.request["collection"])
        self.assertEqual(admin.request["command"]["shardCollection"], "contract." + watch.request["collection"])
        lookup = plan.steps[plan.steps.index(admin) + 1]
        uuid = lookup.expect.fields["rows"][0].fields["info"].fields["uuid"]
        change, = self.events(watch_changes.EXPANDED, 8)
        self.assertEqual(change["collectionUUID"].name, uuid.name)
        self.assertEqual(change["operationDescription"].fields,
                         {"shardKey": admin.request["command"]["key"], "unique": False, "presplitHashedZones": False})
        row = deepcopy(self.rows[watch_changes.EXPANDED, 8])
        row["steps"][3]["actor"] = "shardedDb"
        with self.assertRaises(Unsupported):
            model.compile_program(row)

    def test_catalog_sites_have_a_named_audit_for_every_published_assertion(self):
        audits = {(r["suite"], r["testIndex"]): r for r in sources.rows("assertions")}
        for suite, index in self.rows:
            audit = audits[model.watch_programs.PREFIX + suite + ".json", index]
            self.assertTrue(audit["sites"])
            for site in audit["sites"]:
                self.assertEqual(site["status"], "modeled", site)

    def test_unreviewed_command_and_target_changes_stop_offline(self):
        for i, op, args in ((7, "runCommand", {"command": {"dropDatabase": 1}}),
                            (2, "rename", {"to": "unreviewed", "dropTarget": True})):
            row = deepcopy(self.rows[watch_changes.EXPANDED, i])
            next(s for s in row["steps"] if s["name"] == op)["arguments"] = args
            with self.assertRaises(Unsupported):
                model.compile_program(row)
