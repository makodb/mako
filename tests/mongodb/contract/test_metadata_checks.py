from collections import Counter
from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import metadata_checks as model, placement
from mongo80.metadata_checks import MAX, MIN, Span
from mongo80.terms import Binary, Number, Unsupported, Violation, check


class MetadataChecks(unittest.TestCase):
    baseline = model.healthy("inventory.books")
    other = Binary(bytes(range(16)), 4)

    def test_extraction_and_details_of_each_synthetic_finding(self):
        rows = {r["type"]: r for r in sources.rows("inconsistencies")}
        states = [
            replace(self.baseline, chunks=()),
            replace(self.baseline, tracked=True, field="name", local=self.other,
                    chunks=(Span(MIN, 2), Span(2, MAX))),
            replace(self.baseline, local=None),
            replace(self.baseline, index_prefixes=("_id",)),
            replace(self.baseline, chunks=(Span(-4, -2), Span(0, 2), Span(1, 4))),
            replace(self.baseline, zones=(Span(0, 2), Span(1, 3))),
            replace(self.baseline, zones=(Span(0, 2, "name"),)),
        ]
        seen = set()
        for state in states:
            for result in model.findings(state):
                kind = result.fields["type"]
                fields = result.fields["details"].fields
                self.assertEqual(fields["namespace"], state.namespace)
                self.assertEqual(set(fields), set(rows[kind]["fields"]), kind)
                self.assertEqual(rows[kind]["status"], "offline")
                seen.add(kind)
        self.assertEqual(seen, model.LOCAL)
        self.assertEqual(set(rows) - model.MODELED, model.OPEN)
        self.assertEqual(len(rows), 18)

    def test_no_data_shard_selection_needed_for_missing_or_multiple_chunks(self):
        empty = replace(self.baseline, chunks=())
        result, = model.findings(empty)
        concrete = {"type": "MissingRoutingTable", "description": "routing information unavailable",
                    "details": {"namespace": empty.namespace, "collectionUUID": empty.registered}}
        check(result, concrete, {})
        with self.assertRaises(Violation):
            check(result, {**concrete, "details": {"namespace": empty.namespace, "collectionUUID": self.other}}, {})
        multi = replace(self.baseline, tracked=True, field="_id",
                        chunks=(Span(10, MAX, "_id"), Span(MIN, 10, "_id")))
        item, = model.findings(multi)
        self.assertEqual(item.fields["type"], "TrackedUnshardedCollectionHasMultipleChunks")
        self.assertEqual(item.fields["details"].fields["numChunks"], Number(2, True))

    def test_nested_intervals_do_not_manufacture_gaps(self):
        nested = replace(self.baseline, chunks=(Span(2, 4), Span(0, 1), Span(MIN, MAX)))
        self.assertEqual(Counter(r.fields["type"] for r in model.findings(nested)),
                         {"RoutingTableRangeOverlap": 2})
        self.assertEqual(model.findings(replace(self.baseline, chunks=(Span(MIN, 5), Span(5, MAX)))), [])
        self.assertEqual(model.findings(replace(self.baseline, zones=(Span(1, 3), Span(6, 8)))), [])
        for bad in ((Span(5, 4),), (Span(1, 5), Span(1, 3)), (Span(False, 3),)):
            with self.assertRaises(Unsupported):
                model.findings(replace(self.baseline, chunks=bad))

    def test_healthy_catalog_scopes(self):
        for scope in (("admin", 1), ("inventory", 1), ("inventory", "books")):
            step = placement.consistency(self.baseline.namespace, *scope)
            self.assertEqual(step.expect.fields["cursor"].fields["firstBatch"], [])
        with self.assertRaises(Unsupported):
            placement.consistency(self.baseline.namespace, "inventory", "other")
