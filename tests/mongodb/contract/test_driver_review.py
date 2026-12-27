from copy import deepcopy
import unittest

import contract
import driver_review as review
import sources


class DriverReview(unittest.TestCase):
    def setUp(self):
        self.docs = [{"source": "drivers/ex.md", "kind": "specification",
                      "modalLines": [1, 4], "fencedModalLines": [3]}]
        self.rules = {"x": {}, "y": {"publishedAgainst": "x"}}
        self.log = {"ex.md": [{"lines": [1, 3], "status": "case", "rules": ["x"],
                               "note": "Exercise this particular input."},
                              {"lines": [4], "status": "dispute", "rules": ["y"],
                               "note": "Compare two predictions for one call."}]}

    def test_candidates_include_fenced_terms_once(self):
        before = deepcopy(self.log)
        result = review.review(self.docs, self.rules, self.log)
        stats = review.counts(result)
        self.assertEqual((stats["total"], stats["classified"], stats["fenced"]), (3, 3, 1))
        self.assertEqual(stats["status"]["dispute"], 1)
        self.assertEqual(stats["status"]["case"], 2)
        self.assertEqual(stats["byEntry"]["case"], 1)
        self.assertEqual(stats["byEntry"]["dispute"], 1)
        self.assertEqual(stats["entries"], 2)
        self.assertIn("[2](#exmd)", review.render(result))
        self.assertEqual(before, self.log)
        self.assertIn("#L3-L4", review.link("ex.md", [1, 3, 4]))

    def test_locations_are_closed_over_a_whole_reviewed_source(self):
        for lines in ([1], [1, 3, 4], [1, 2, 3], [1, 3, 3], [True, 3], [3, 1]):
            self.log["ex.md"][0]["lines"] = lines
            with self.subTest(lines=lines), self.assertRaises(ValueError):
                review.review(self.docs, self.rules, self.log)
        with self.assertRaisesRegex(ValueError, "duplicate review key"):
            review.unique([("one", 1), ("one", 2)])
        with self.assertRaisesRegex(ValueError, "unrecognized review"):
            review.review([], self.rules, self.log)

    def test_evidence_and_disputes_must_link_to_the_registry(self):
        for keys in ([], ["x"], ["z"], ["y", "y"]):
            self.log["ex.md"][1]["rules"] = keys
            with self.subTest(keys=keys), self.assertRaises(ValueError):
                review.review(self.docs, self.rules, self.log)

    def test_snapshot_and_initial_reviews(self):
        rows = review.load(contract.rulebook())
        stats = review.counts(rows)
        self.assertEqual((stats["files"], stats["total"], stats["fenced"]), (92, 3857, 246))
        self.assertEqual(stats["classified"], sum(len(r["lines"]) for r in rows if r["groups"]))
        self.assertEqual(stats["reviewed"], stats["files"])
        self.assertEqual(stats["classified"], stats["total"])
        self.assertEqual(stats["entries"], sum(stats["byEntry"].values()))
        self.assertEqual(stats["entries"], sum(len(r["groups"]) for r in rows))
        pinned = {r["source"]: r for r in rows}
        for name, prose, fenced in (("crud/crud.md", 44, 91), ("crud/bulk-write.md", 59, 11),
                                    ("find_getmore_killcursors_commands/find_getmore_killcursors_commands.md", 31, 0)):
            row = pinned[name]
            self.assertEqual(len(row["lines"]), prose + fenced)
            self.assertEqual(len(row["fenced"]), fenced)
            self.assertTrue(row["groups"])
        actual = (sources.SPEC / "driver-review.md").read_text()
        self.assertTrue(actual == review.render(rows) + "\n", "regenerate driver-review.md")
