from dataclasses import replace
import unittest

import contract
from mongo80 import aggregation, fusion, fusion_cases as cases
from mongo80.expressions import ExpressionFailure
from mongo80.terms import Unsupported, Violation, check


def explicit(branches, weights=None):
    stage = cases.fuse(branches, weights)
    return aggregation.pipeline(cases.data(), [stage] + cases.scores(), set())


class FusionTests(unittest.TestCase):
    def test_manual_three_document_example_matches_fraction(self):
        data = [{"_id": i} for i in range(1, 4)]
        combined = fusion.compute(data, {"a": data, "b": data[::-1]}, {})
        self.assertEqual(len(combined), 3)
        row, n, d = next(item for item in combined if item[0]["_id"] == 1)
        self.assertEqual(n * 61 * 63, d * (61 + 63))
        self.assertEqual(fusion.rounded(n, d), 0.03226646)
        self.assertEqual(row, {"_id": 1})

    def test_order_changes_with_pipeline_weights(self):
        for weights, ids in (({}, [1, 3, 2, 4, 5]), ({"second": 0}, [1, 2, 3, 4, 5]),
                             ({"first": 0.5, "second": 3}, [1, 3, 4, 5, 2])):
            self.assertEqual([r["_id"] for r in explicit(cases.branches(), weights)], ids)

    def test_absent_pipeline_contributes_zero_and_duplicates_collapse(self):
        rows = explicit(cases.subset(), {"first": 2})
        self.assertEqual([r["_id"] for r in rows], [3, 1, 2, 4, 5])
        self.assertEqual([r["rrf"] for r in rows],
                         [round(x, 8) for x in (2 / 63 + 1 / 61, 2 / 61, 2 / 62, 1 / 62, 1 / 63)])
        for invalid in (rows[1:], rows[::-1], rows + rows[:1], [{**rows[0], "rrf": 0.0}, *rows[1:]]):
            with self.assertRaises(Violation):
                check(rows, invalid, {})

    def test_metadata_has_to_be_requested_and_materialized(self):
        stage = cases.fuse(cases.branches(), details=True)
        plain = aggregation.pipeline(cases.data(), [stage], set())
        self.assertTrue(all("explanation" not in r and "scoreDetails" not in r for r in plain))
        pattern = aggregation.pipeline(cases.data(), [stage, {"$addFields": {"explanation": fusion.DETAILS}}], set())
        check(pattern, [{**r, "explanation": {"details": []}} for r in plain], {})
        with self.assertRaises(Violation):
            check(pattern, plain, {})

    def test_tied_totals_do_not_imply_id_order(self):
        for weight in (None, {"a": 0, "b": 0}):
            with self.assertRaisesRegex(Unsupported, "tie"):
                explicit({"a": [{"$sort": {"_id": 1}}], "b": [{"$sort": {"_id": -1}}]}, weight)

    def test_only_documented_rejections_have_a_failure_prediction(self):
        for name, args in (("count", {}), ("names", {"": []}), ("rank", {"a": [{"$match": {}}]}),
                           ("selection", {"a": [{"$sort": {"_id": 1}}, {"$project": {"_id": 1}}]})):
            with self.assertRaisesRegex(ExpressionFailure, "fusion." + name):
                explicit(args)
        with self.assertRaisesRegex(ExpressionFailure, "fusion.weight"):
            explicit(cases.branches(), {"second": -1})
        with self.assertRaises(Unsupported):
            explicit({"a": [{"$search": {}}]})

    def test_c_driver_keeps_the_rank_order_through_getmore(self):
        for history in cases.clients():
            result = history.steps[1].expect.fields
            if history.profile == "standalone":
                self.assertEqual([cmd["name"] for cmd in result["events"]], ["aggregate"])
                self.assertEqual(result["rows"], [])
                self.assertFalse(result["success"])
                self.assertEqual(result["error"].fields["code"], 224)
                continue
            self.assertEqual(history.profile, cases.PROFILE)
            self.assertEqual([cmd["name"] for cmd in result["events"]], ["aggregate", "getMore", "getMore"])
            self.assertEqual(len({r["_id"] for r in result["rows"]}), 5)

    def test_source_and_driver_success_need_the_enabled_profile(self):
        by_name = {h.name: h for h in cases.histories()}
        self.assertEqual(cases.arguments(), ["--setParameter", "featureFlagRankFusionBasic=true",
                                            "--setParameter", "featureFlagRankFusionFull=true"])
        for suffix in ("default", "single", "weight", "zero", "union", "scores", "details", "metadata"):
            active = by_name["aggregate-fusion_" + suffix]
            off = by_name["aggregate-fusion_off_" + suffix]
            self.assertEqual(active.steps[2].request["pipeline"], off.steps[2].request["pipeline"])
            check(off.steps[2].expect, {"ok": 0, "code": 224, "errmsg": "feature disabled"}, {})
            for wrong in ({"ok": 1}, {"ok": 0, "code": 2, "errmsg": "bad argument"}):
                with self.assertRaises(Violation):
                    check(off.steps[2].expect, wrong, {})
            for plan, value in ((active, True), (off, False)):
                reply = {"ok": 1, "featureCompatibilityVersion": {"version": "8.0"},
                         **{name: {"value": value} for name in cases.FLAGS}}
                check(plan.steps[0].expect, reply, {})
                reply[cases.FLAGS[0]]["value"] = not value
                with self.assertRaises(Violation):
                    check(plan.steps[0].expect, reply, {})
        with self.assertRaisesRegex(ValueError, "rank fusion profile"):
            contract.validate([replace(active, profile="standalone")], contract.rulebook())
