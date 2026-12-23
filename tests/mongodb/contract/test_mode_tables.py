"""The published concern tables require paired, deployment-specific effect checks."""

from copy import deepcopy
from dataclasses import replace
import unittest

import mode_tables as tables
import sources
from mongo80 import named_concerns, routed_concerns
from mongo80.terms import ok


def inventory():
    return {row["command"]: {"writeConcern": deepcopy(row["writeConcern"])}
            for row in sources.rows("commands") if not row["removed"]}


class ModeTables(unittest.TestCase):
    def test_both_settings_require_the_same_independent_case(self):
        plans = [*named_concerns.histories(), *routed_concerns.histories()]
        entries = inventory()
        self.assertEqual(tables.bind(entries, plans),
                         {"paired": 26, "majority": 26, "unknown": 26, "replica": 8, "router": 18})
        source_cases = [item for entry in entries.values() for item in entry["writeConcern"].get("modes", ())]
        self.assertEqual(len({(item["source"], item["line"]) for item in source_cases}), 26)
        self.assertEqual(sum(not item["writesOnUnknown"] for item in source_cases), 7)
        cases = {item["case"] for item in source_cases if item["profile"] == "two-shards"}
        self.assertEqual(cases, set(routed_concerns.CASES))
        for item in source_cases:
            for row in item["checks"].values():
                self.assertTrue(row["observations"])
                self.assertLess(row["request"], min(row["observations"]))
        self.assertEqual(tables.bind(inventory(), [p for p in plans if "missing" not in p.name])["paired"], 8)
        self.assertEqual(tables.bind(inventory(), [named_concerns.direct("remove", True)])["paired"], 0)

    def test_renamed_or_unobserved_operation_cannot_replace_a_matching_case(self):
        plan = routed_concerns.history("map_all_cross", True)
        spec, = [s for s in inventory()["mapReduce"]["writeConcern"]["modes"] if s["case"] == "map_all_cross"]
        index = next(i for i, s in enumerate(plan.steps) if s.command == "mapReduce")
        op = plan.steps[index]
        for bad in (replace(plan, steps=plan.steps[:index+1]),
                    replace(plan, steps=(*plan.steps[:index], replace(op, expect=ok()), *plan.steps[index+1:])),
                    replace(plan, profile="replica")):
            with self.assertRaises(ValueError):
                tables.witness(bad, "mapReduce", spec, True)
            with self.assertRaises(ValueError):
                tables.bind(inventory(), [bad])
        for wrong in ({"writesOnUnknown": True}, {"shardedInput": False}, {"case": "map_all"}):
            with self.assertRaises(ValueError):
                tables.witness(plan, "mapReduce", {**spec, **wrong}, True)

    def test_source_shape_cannot_silently_lose_a_table_entry(self):
        row = ("commands.push({\n    req: {insert: collName},\n    confirmFunc: function() {},\n"
               "    isExpectedToWriteOnWriteConcernFailure: true,\n});\n")
        for text in ("", row, row * 18, row.replace("req", "alias"),
                     row.replace("isExpectedToWriteOnWriteConcernFailure", "unknown")):
            with self.assertRaises(ValueError):
                list(tables.parse(tables.ROUTED, text))
