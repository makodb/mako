from copy import deepcopy
import unittest

import contract
import driver_scope as scope
import sources


class DriverSources(unittest.TestCase):
    def test_tree(self):
        rows = sources.rows("driver_scope")
        paths = [r["source"] for r in rows]
        self.assertEqual(paths, sorted(p for p in sources.manifest()
                                       if p.startswith("drivers/") and p.endswith((".md", ".rst", ".txt"))))
        self.assertEqual(len(paths), 163)
        redirects = [r for r in rows if r["kind"] == "redirect"]
        self.assertEqual(len(redirects), 54)
        self.assertTrue(all(r["target"] in paths and r["target"].endswith(".md") for r in redirects))
        self.assertEqual([r["source"] for r in redirects if r["target"] != r["link"]], ["drivers/dbref.rst"])
        self.assertEqual([r["source"] for r in rows if r["kind"] == "deprecated"], ["drivers/driver-bulk-update.rst"])
        with self.assertRaisesRegex(ValueError, "tree"):
            scope.inventory({k: "" for k in paths[1:]}, sources.ORIGINS["drivers"])
        with self.assertRaisesRegex(ValueError, "tree"):
            scope.inventory({k: "" for k in paths}, dict(sources.ORIGINS["drivers"], revision="head"))

    def test_scan(self):
        doc = "\n".join(["## Prose Tests", "Drivers MUST NOT.", "### Case A", "SHOULD", "~~~text",
                         "MUST", "## ignored", "~~~", " ```", "MAY", " ```", "## Other",
                         "REQUIRED", "## Changelog", "MAY", "### Another change", "MUST", "## New", "OPTIONAL"])
        self.assertEqual(scope.scan(doc), {"prose": [[1, 11]], "modalLines": [2, 4, 13, 19],
                                           "fencedModalLines": [6, 10], "testPlans": []})
        self.assertEqual(scope.scan("## Changelog\n```python\n# MUST\n```")["fencedModalLines"], [])

    def test_plan_boundaries_and_links(self):
        doc = "\n".join(["# Service test plan", "## Prose tests", "See [Suite](tests/README.md#run).",
                         "~~~md", "[no](external.md)", "# Testing plan", "~~~", "See `local-tests.md`.",
                         "## Changelog", "### Test Plan", "See [old](old.md).", "# Second topic",
                         "## **Test Plan**", "See [external](https://example.org/path.md)."])
        scan = scope.scan(doc)
        self.assertEqual(scan["prose"], [[2, 8]])
        self.assertEqual(scan["testPlans"], [
            {"lines": [1, 8], "links": ["local-tests.md", "tests/README.md"]},
            {"lines": [13, 14], "links": []}])

    def test_plan_example_is_not_a_direct_citation(self):
        from collections import Counter
        rows = sources.rows("driver_scope")
        summary = scope.summarize(rows, contract.rulebook())
        plans = summary["testPlans"]
        self.assertEqual(Counter(p["basis"] for p in plans), {"direct": 18, "linked": 22, "related": 2})
        self.assertEqual(len(plans), 42)
        self.assertIn("### Driver test plans", list(scope.markdown(summary)))
        for p in plans:
            self.assertEqual(p["example"] in p["direct"], p["basis"] == "direct")
            self.assertEqual(p["example"] is None, p["basis"] == "open")
            self.assertLessEqual(set(p["targets"]), set(p["links"]))
        by_path = {p["source"].removeprefix("drivers/"): p for p in plans}
        self.assertEqual(by_path["ocsp-support/tests/README.md"]["lines"], [1, 162])
        self.assertIn("client.message_sizes", by_path["message/OP_MSG.md"]["direct"])
        self.assertEqual(by_path["max-staleness/max-staleness.md"]["targets"],
                         ["drivers/max-staleness/max-staleness-tests.md"])
        self.assertEqual(by_path["gridfs/gridfs-spec.md"]["basis"], "related")

    def test_unregistered_plan_or_example_stops_the_review(self):
        rows = sources.rows("driver_scope")
        rules = contract.rulebook()
        with self.assertRaisesRegex(ValueError, "missing test plan example"):
            scope.summarize(rows, {key: value for key, value in rules.items() if key != "client.message_sizes"})
        with self.assertRaisesRegex(ValueError, "missing driver test plans"):
            scope.summarize([r for r in rows if r["source"] != "drivers/auth/auth.md"], rules)
        changed = deepcopy(rows)
        row, = (r for r in changed if r["source"] == "drivers/message/OP_MSG.md")
        row["testPlans"] *= 2
        with self.assertRaisesRegex(ValueError, "repeated"):
            scope.summarize(changed, rules)
        row["testPlans"][0]["links"] = ["drivers/missing.md"]
        with self.assertRaisesRegex(ValueError, "unregistered test plan document"):
            scope.summarize(changed, rules)

    def test_line_overlap_is_not_document_credit(self):
        path = "drivers/tests/README.md"
        source = [{"source": path, "kind": "tests", "modalLines": [1, 4, 6], "prose": [[1, 3], [4, 5]]}]
        before = deepcopy(source)
        rules = {"a": {"evidence": [f"{path}#L4-L5", f"{path}#L4", "drivers/other.md#L1-L3"]},
                 "b": {"evidence": [f"{path}#L5-L6"]}}
        row, = scope.summarize(source, rules)["files"]
        self.assertEqual(row["uncited"], [1])
        self.assertEqual(row["rules"], 2)
        self.assertEqual([s["rules"] for s in row["prose"]], [[], ["a", "b"]])
        self.assertEqual(before, source)

    def test_missing_citation_stays_visible(self):
        rows = sources.rows("driver_scope")
        self.assertEqual(sum(len(r.get("prose", [])) for r in rows), 32)
        rules = contract.rulebook()
        summary = scope.summarize(rows, rules)
        self.assertEqual(summary["documents"]["specification"], 55)
        self.assertEqual(sum(f["modalLines"] for f in summary["files"]), 3611)
        entry, = (r for r in summary["files"] if r["source"] == "drivers/retryable-reads/tests/README.md")
        self.assertIn("client.fault_retry_read_limit", entry["prose"][0]["rules"])
        self.assertIn("## Driver specification sources", list(scope.markdown(summary)))
