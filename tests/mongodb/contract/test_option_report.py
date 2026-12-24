"""Check frozen option evidence, including failures masked by other passing attempts."""

from copy import deepcopy
import unittest

import option_evidence
import option_report as report
import sources
from test_option_evidence import book, operation, sites
from mongo80.terms import fail


MANUAL = {("find", "n"): {"type": "integer", "cells": ["manual/reference/command/find.txt#L8"]}}


def fixture(missed=(2,)):
    good = operation(1)
    bad = operation("x", expect=fail(14), invalid_type="n")
    other = operation(2, expect=fail(2))
    index = option_evidence.collect(book(), sites(good, bad, other, missed=missed))
    counts = {"total": 1, "plannedPositive": 1, "passedPositive": int(1 not in missed)}
    return {"optionEvidence": index, "suites": ["all"], "paths": {"manualOptions": counts}}


def audit(data, missed=(2,)):
    failures = [{"history": "check", "profile": "standalone", "command": "find", "step": i} for i in missed]
    return report.reconcile(data, MANUAL, {"check"}, failures)


class OptionReportTests(unittest.TestCase):
    def test_historical_type_overrides_are_data(self):
        cells = sources.rows("commands")
        table = """REFINEMENTS = {("mapReduce", 158, "finalize", "javascript or string"):
                                     ("javascript or string or null", "map.null")}"""
        overrides = report.refinements(table + "\nraise RuntimeError('untrusted file')")
        self.assertEqual(report.cells(cells, overrides)["mapReduce", "finalize"]["type"],
                         "javascript or string or null")
        self.assertEqual(report.cells(cells, {})["mapReduce", "finalize"]["type"], "javascript or string")
        for bad in ("", table + "\n" + table, "REFINEMENTS = {1: 2}", "REFINEMENTS = {1: execute()}",
                    "REFINEMENTS = {1: 2, 1: 3}", table.replace("158", "True")):
            with self.assertRaises(ValueError):
                report.refinements(bad)

    def test_all_cells_resolve_including_shared_and_repeated_rows(self):
        records = report.cells(sources.rows("commands"))
        self.assertEqual((sum(len(r["cells"]) for r in records.values()), len(records)), (461, 460))
        self.assertEqual(len(records["createUser", "digestPassword"]["cells"]), 2)
        self.assertEqual(records["createRole", "authenticationRestrictions[].clientSource"]["type"],
                         "array of strings")
        self.assertEqual(records["bulkWrite", "ops[].hint"]["type"], "document or string")

    def test_overlap_and_uncredited_pairs(self):
        result = audit(fixture())
        self.assertEqual(result["totals"]["paired"], {"planned": 1, "passed": 1})
        result.update(revision="abc", contract="123", auditSHA256="456", manual="https://example.org/")
        text = report.markdown(result)
        self.assertIn("0/1 | 0/1 | 1/1 | 1/1", text)
        self.assertIn("typePair in `all/standalone/check` at 2 with control 1", text)
        self.assertEqual(report.focused(result, "find.n")["sources"],
                         ["https://example.org/reference/command/find.txt#L8"])
        with self.assertRaises(ValueError):
            report.focused(result, "find.query")
        for missed in ((), (1,), (2,), (3,), (1, 2, 3)):
            audit(fixture(missed), missed)

    def test_disallow_changed_counts_cells_positions_or_controls(self):
        for path, value in (
                (("distinct",), True), (("totals", "paired", "passed"), 2),
                (("options", 0, "cells"), ["manual/reference/command/find.txt#L9"]),
                (("options", 0, "path"), "m"), (("options", 0, "type"), "string"),
                (("options", 0, "accepted", "example", "history"), "other"),
                (("options", 0, "typePair", "example", "control"), 2),
                (("options", 0, "typePair", "planned"), 2),
                (("options", 0, "typePair", "passed"), True),
                (("options", 0, "typePair", "uncredited", 0, "positions"), [1]),
                (("options", 0, "typePair", "uncredited", 0, "step"), 3),
                (("options", 0, "invalidType", "example", "verified"), True)):
            data = fixture()
            item = data["optionEvidence"]
            for k in path[:-1]:
                item = item[k]
            item[path[-1]] = value
            with self.assertRaises(ValueError, msg=str(path)):
                audit(data)
        data = fixture()
        data["paths"]["manualOptions"]["total"] += 1
        with self.assertRaises(ValueError):
            audit(data)
        with self.assertRaises(ValueError):
            audit(fixture(), ())

    def test_reject_repeated_uncredited_attempt_even_if_totals_agree(self):
        data = fixture()
        failure = data["optionEvidence"]["options"][0]["typePair"]
        failure["uncredited"].append(deepcopy(failure["uncredited"][0]))
        failure["planned"] += 1
        with self.assertRaisesRegex(ValueError, "duplicate uncredited"):
            audit(data)
