"""Check metadata responses on either side of the BSON return limit and typed Linux diagnostics."""

from dataclasses import replace
import unittest

import bsoncodec
import declaration_coverage
from mongo80 import diagnostics, fields, metadata
from mongo80.terms import Long, Millis, RepeatedText, Unsupported, Violation, check


class IndexedCatalog(unittest.TestCase):
    def setUp(self):
        self.steps = metadata.oversized().steps
        self.large = self.steps[-4].expect
        self.findings = self.large.fields["apiVersionErrors"]

    def test_two_disjoint_databases_cover_the_whole_scope(self):
        self.assertEqual(len(self.steps), 105)
        self.assertEqual(self.findings.index, RepeatedText("a", 200000))
        self.assertTrue(fields.compatible("string", self.findings.index))
        self.assertFalse(fields.compatible("int", self.findings.index))
        expected = []
        for step in self.steps[1:101]:
            self.assertEqual(step.command, "createIndexes")
            expected.append(step.request["$db"] + "." + step.request["createIndexes"])
            index, = step.request["indexes"]
            self.assertEqual(index, {"key": {"p": 1}, "name": self.findings.index, "sparse": True})
        self.assertEqual(tuple(expected), self.findings.namespaces)
        self.assertEqual(bsoncodec.encode({"x": self.findings.index}), bsoncodec.encode({"x": "a" * 200000}))
        for i, step in enumerate(self.steps[-3:-1]):
            findings = step.expect.fields["apiVersionErrors"]
            self.assertFalse(findings.truncated)
            self.assertEqual(findings.namespaces, tuple(expected[50 * i:50 * (i + 1)]))
            self.assertTrue(all(ns.split(".")[0] == step.request["db"] for ns in findings.namespaces))
        self.assertFalse(self.steps[-1].request["apiParameters"]["strict"])
        self.assertEqual(declaration_coverage.mention(self.large, ("apiVersionErrors", "[]", "ns")), "required")

    def row(self, ns):
        return {"ns": ns, "code": 323, "codeName": "APIStrictError", "errmsg": "index " + "a" * 200000}

    def test_only_distinct_nonempty_proper_subsets_with_a_flag(self):
        rows = [self.row(ns) for ns in self.findings.namespaces]
        sample = {"ok": 1, "apiVersionErrors": [rows[-1], rows[0]], "hasMoreErrors": True}
        check(self.large, sample, {})
        for bad in ([], rows, [rows[0]] * 2, [self.row("unknown.db")], [dict(rows[0], ns=[])],
                    [dict(rows[0], errmsg="a" * 199999)], [dict(rows[0], code=321)]):
            with self.assertRaises(Violation):
                check(self.large, dict(sample, apiVersionErrors=bad), {})
        for bad in (False, 1, None):
            with self.assertRaises(Violation):
                check(self.large, dict(sample, hasMoreErrors=bad), {})
        del sample["hasMoreErrors"]
        with self.assertRaises(Violation):
            check(self.large, sample, {})
        with self.assertRaises(Unsupported):
            replace(self.findings, namespaces=("a", "a"))

    def test_scoped_reply_must_account_for_every_index(self):
        expected = self.steps[-2].expect
        names = expected.fields["apiVersionErrors"].namespaces
        rows = [self.row(ns) for ns in reversed(names)]
        check(expected, {"ok": 1, "apiVersionErrors": rows}, {})
        for bad in (rows[:-1], rows[1:] + [rows[-1]], [self.row(self.findings.namespaces[0]), *rows[1:]]):
            with self.assertRaises(Violation):
                check(expected, {"ok": 1, "apiVersionErrors": bad}, {})
        with self.assertRaises(Violation):
            check(expected, {"ok": 1, "apiVersionErrors": rows, "hasMoreErrors": True}, {})


class HostSummary(unittest.TestCase):
    def test_linux_specific_fields(self):
        fields = {"currentTime": Millis(10), "hostname": "example", "cpuAddrSize": 64, "numCores": 2,
                  "numCoresAvailableToProcess": 2, "numPhysicalCores": 1, "numCpuSockets": 1,
                  "numNumaNodes": 1, "cpuArch": "x86_64", "memSizeMB": Long(1000), "memLimitMB": Long(500),
                  "numaEnabled": False}
        os = {"type": "Linux", "name": "Test", "version": "1.0"}
        expected = diagnostics.diagnostic({"hostInfo": 1}).expect
        valid = {"ok": 1, "os": os, "system": fields, "extra": {}}
        check(expected, valid, {})
        for change in ({"system": dict(fields, memLimitMB=500)}, {"system": dict(fields, memSizeMB=1000)},
                       {"os": dict(os, name="")}, {"os": dict(os, version="")}, {"extra": False}):
            with self.assertRaises(Violation):
                check(expected, {**valid, **change}, {})
        del valid["extra"]
        with self.assertRaises(Violation):
            check(expected, valid, {})
