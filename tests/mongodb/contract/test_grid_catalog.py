"""Existing GridFS indexes, queries, setup failure and recovery."""

from copy import deepcopy
import unittest

from mongo80 import grid_catalog as grid
from mongo80.terms import Long, Violation, check


def operations(plan, rule):
    return [s for s in plan.steps if rule in s.rules]


def events(step):
    return [e["name"] for e in step.expect.fields["events"]]


class GridCatalogTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = {p.name.removeprefix("driver-grid_catalog_"): p for p in grid.histories()}

    def test_numeric_equivalence_requires_both_keys_in_order(self):
        for a in grid.NUMBERS:
            for b in grid.NUMBERS:
                plan = self.cases[a + "_" + b]
                probe, = operations(plan, grid.PROBE)
                self.assertEqual(events(probe), ["find", "listIndexes", "listIndexes"])
                catalog = operations(plan, grid.READBACK)[0]
                items = catalog.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                rows = [{"name": "_id_", "key": {"_id": 1}, "v": 2},
                        {"name": "preexisting", "key": {"filename": grid.NUMBERS[a],
                                                         "uploadDate": grid.NUMBERS[b]}, "v": 2}]
                check(items, rows, {})
                for key in (dict(reversed(rows[1]["key"].items())), {**rows[1]["key"], "filename":
                            1 if a != "int" else Long(1)}):
                    with self.assertRaises(Violation):
                        check(items, [rows[0], {**rows[1], "key": key}], {})
        for name, missing in (("file_only", 1), ("chunk_only", 1), ("reverse", 2), ("trailing", 2)):
            probe, = operations(self.cases[name], grid.PROBE)
            self.assertEqual(events(probe).count("createIndexes"), missing)

    def test_bucket_emptiness_versus_id_one(self):
        for label in ("one", "two", "oid"):
            probe, = operations(self.cases["seed_" + label], grid.PROBE)
            first = probe.expect.fields["events"][0]
            self.assertEqual(first["command"].fields["filter"], {"_id": 1})
            if label == "one":
                self.assertEqual(events(probe), ["find"])
            else:
                self.assertEqual(events(probe), ["find", "listIndexes", "listIndexes"])
                self.assertEqual(probe.review.rule, grid.NONEMPTY)
                self.assertEqual(len(probe.review.expect.fields["events"]), 1)

    def test_constraint_is_distinct_from_the_key_pattern(self):
        plan = self.cases["nonunique"]
        probe, = operations(plan, grid.PROBE)
        self.assertEqual(probe.review.rule, grid.UNIQUE)
        self.assertNotIn("createIndexes", events(probe))
        self.assertEqual(probe.review.expect.fields["events"][-1]["name"], "createIndexes")
        _, actual, control = operations(plan, grid.READBACK)
        self.assertEqual(actual.review.rule, grid.UNIQUE_READ)
        self.assertEqual(actual.review.expect, control.expect)
        self.assertNotEqual(actual.expect, control.expect)

    def test_failed_index_is_retried_after_repair(self):
        plan = self.cases["duplicate"]
        write, = operations(plan, "client.grid_catalog_error")
        first, close, again = operations(plan, "client.grid_catalog_status")
        self.assertEqual(events(write).count("createIndexes"), 2)
        self.assertEqual(write.expect.fields["count"], -1)
        self.assertFalse(close.expect.fields["success"])
        self.assertEqual(first.expect, again.expect)
        self.assertEqual(first.expect.fields["error"].fields["code"], 11000)
        probe, = operations(plan, grid.PROBE)
        self.assertEqual(events(probe), ["find", "listIndexes", "listIndexes", "createIndexes"])
        self.assertEqual(probe.expect.fields["events"][-1]["command"].fields["createIndexes"],
                         "grid_catalog_duplicate.chunks")

    def test_lookup_options_and_three_ordered_batches(self):
        omitted, yes, no, batched, empty = operations(self.cases["search"], "client.grid_search_files")
        command = omitted.expect.fields["events"][0]["command"]
        for call, mode in ((yes, True), (no, False)):
            self.assertEqual(call.request["opts"], {**omitted.request["opts"], "allowDiskUse": mode})
            with self.assertRaises(Violation):
                check(command, {**command.fields, "allowDiskUse": mode}, {})
        self.assertEqual(events(batched), ["find", "getMore", "getMore"])
        rows = batched.expect.fields["rows"]
        self.assertEqual(len(rows), 5)
        self.assertEqual(yes.expect.fields["rows"], rows[1:4])
        with self.assertRaises(Violation):
            check(rows, list(reversed(deepcopy(rows))), {})
        self.assertEqual(empty.expect.fields["rows"], [])
