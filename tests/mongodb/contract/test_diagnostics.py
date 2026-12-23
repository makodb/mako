import unittest

import contract
from mongo80.diagnostics import diagnostic, invalid
from mongo80.database_hash import DatabaseHash
from mongo80.range_size import RangeSize
from mongo80.usage import Usage
from mongo80.statistics import database, measurements, octets, populate, sample
from mongo80.terms import Bind, Elements, Kind, Long, Unsupported, Violation, check


class DiagnosticsTests(unittest.TestCase):
    def test_host_scope_review_does_not_admit_an_empty_success(self):
        [history] = invalid()
        probe, valid = history.steps
        self.assertEqual((probe.request["$db"], valid.request["$db"]), ("contract", "admin"))
        self.assertEqual(probe.review.rule, "diagnostic.host_scope")
        self.assertEqual(probe.expect, valid.expect)
        with self.assertRaises(Violation):
            check(probe.expect, {"ok": 0}, {})
        check(probe.review.expect, {"ok": 0}, {})
        with self.assertRaises(Violation):
            check(probe.expect, {"ok": 1}, {})
        with self.assertRaises(Violation):
            check(probe.review.expect, {"ok": 1}, {})
        with self.assertRaises(Violation):
            check(valid.expect, {"ok": 0}, {})

    def test_host_and_launch_metadata_reject_invalid_shapes(self):
        system = diagnostic({"hostInfo": 1}).expect.fields["system"].fields
        for field, invalid in (("currentTime", 123), ("cpuAddrSize", 16), ("numCores", 0),
                               ("memSizeMB", True), ("hostname", ""), ("numPhysicalCores", 0),
                               ("numNumaNodes", -1), ("numCpuSockets", 0), ("numaEnabled", 1)):
            with self.assertRaises(Violation):
                check(system[field], invalid, {})
        opts = diagnostic({"getCmdLineOpts": 1}).expect
        check(opts, {"ok": 1, "argv": ["server"], "parsed": {}}, {})
        for bad in ([], ["server", False], {}):
            with self.assertRaises(Violation):
                check(opts, {"ok": 1, "argv": bad, "parsed": {}}, {})

    def test_usage_metrics_cannot_move_between_categories_or_collections(self):
        m = Usage("sample")
        m.issue({"insert": "active", "documents": [{"_id": 1}]})
        with self.assertRaises(Unsupported):
            m.finish()
        m.observe()
        rows = m.steps[-1].expect.fields["totals"].fields
        for collection in ("active", "idle"):
            for key, field in rows["usage_sample." + collection].fields.items():
                changed = collection == "active" and key in ("writeLock", "total", "insert")
                counter = field.fields["count"].kind
                env = {counter.previous.name: 42}
                check(counter, Long(42 + changed), env)
                with self.assertRaises(Violation):
                    check(counter, 42 + (not changed), env)
                elapsed = field.fields["time"].kind
                env = {elapsed.previous.name: Long(101)}
                check(elapsed, 101 + changed, env)
                with self.assertRaises(Violation):
                    check(elapsed, 100, env)

    def test_data_size_field_must_report_exact_and_estimated_quantities(self):
        m = RangeSize()
        m.measure()
        env = {}
        reply = m.model.steps[-1].expect
        for bad in ({"ok": 1, "measure": 3}, {"ok": 1, "x": 384, "y": 384}, {"ok": 0, "measure": 384}):
            with self.assertRaises(Violation):
                check(reply, bad, env)
        totals = {"ok": 1, "numObjects": Long(3), "millis": 0}
        with self.assertRaises(Violation):
            check(reply, {**totals, "measure": Long(384)}, env)
        check(reply, {**totals, "size": Long(384)}, env)
        two = {**totals, "numObjects": 2}
        m.measure("v", 5, 25)
        with self.assertRaises(Violation):
            check(m.model.steps[-1].expect, {**two, "size": 192}, env)
        m.model.issue({"createIndexes": "items", "indexes": [{"name": "by_value", "key": {"v": 1}}]})
        m.measure("v", 5, 25)
        exact = m.model.steps[-1].expect
        m.measure("v", 5, 25, True)
        estimate = m.model.steps[-1].expect
        check(exact, {**two, "size": 192}, env)
        check(estimate, {**two, "size": 256, "estimate": True}, env)
        for bad in ({**two, "size": 192}, {**two, "other": 256}, {**two, "size": 256, "estimate": False}):
            with self.assertRaises(Violation):
                check(estimate, bad, env)
        m.measure("v", 10, 30)
        check(m.model.steps[-1].expect, {**two, "size": 192}, env)
        with self.assertRaises(Unsupported):
            m.measure("v", 30, 10)

    def test_hash_selection_and_repeatability(self):
        m = DatabaseHash()
        m.measure()
        first = m.steps[-1].expect.fields
        m.measure(["base", "missing"])
        selected = m.steps[-1].expect.fields
        self.assertEqual(set(selected["uuids"]), {"base"})
        self.assertEqual(selected["uuids"]["base"], m.identities["base"])
        env = {}
        check(first["collections"]["base"], "b" * 32, env)
        with self.assertRaises(Violation):
            check(selected["collections"], {"base": "a" * 32}, env)
        m.measure(["catalog_hash.base"])
        omitted = m.steps[-1].expect.fields
        self.assertEqual(omitted["collections"], {})
        with self.assertRaises(Violation):
            check(omitted["md5"], "0" * 32, {})

    def test_flat_bson_size_counts_bytes_and_checks_scale(self):
        self.assertEqual(octets({}), 5)
        self.assertEqual(octets({"_id": 1}), 14)
        self.assertEqual(octets({"é": "冬"}), 17)
        for n in (64, 128, 192):
            self.assertEqual(octets(sample(1, n)), n)
        size, avg = measurements([sample(1, 64), sample(2, 128)], 4.75)
        self.assertEqual((size.value, avg.value), (48, 96))
        for row in ({"x": True}, {"x": Long(1)}, {"x": []}, {"x": 2**31}):
            with self.assertRaises(Unsupported):
                octets(row)
        with self.assertRaises(Unsupported):
            measurements([sample(1, 65)], 4)

    def test_allocations_are_constrained_within_each_reply(self):
        m = populate("totals")
        database(m, free=1)
        expected = m.steps[-1].expect
        value = {"ok": 1, "db": m.database, "collections": 1, "views": 0, "objects": 3,
                 "avgObjSize": 128, "dataSize": 384, "scaleFactor": 1, "indexes": 1,
                 "storageSize": 4096, "indexSize": 1024, "totalSize": 5120,
                 "fsUsedSize": 5000, "fsTotalSize": 8000,
                 "freeStorageSize": 512, "indexFreeStorageSize": 2, "totalFreeStorageSize": 514}
        check(expected, value, {})
        for bad in ({"totalSize": 4096}, {"totalFreeStorageSize": 513}, {"storageSize": -1},
                    {"fsUsedSize": 0}, {"fsTotalSize": 4999}, {"fsTotalSize": float("inf")},
                    {"indexSize": float("inf"), "totalSize": float("inf")}, {"dataSize": 768}):
            env = {}
            with self.assertRaises(Violation):
                check(expected, {**value, **bad}, env)
            self.assertFalse(env)
        database(m)
        with self.assertRaises(Violation):
            check(m.steps[-1].expect, value, {})

    def test_consistent_build_revision_and_typed_engine_list(self):
        expected = diagnostic({"buildInfo": 1}).expect
        value = {"ok": 1, "versionArray": [8, 0, 12, 0], "version": "8.0.12",
                 "gitVersion": "source", "debug": False, "storageEngines": ["disk"],
                 "maxBsonObjectSize": 2**24, "bits": 64, "modules": []}
        check(expected, value, {})
        check(expected, {**value, "version": "8.0.12-rc", "versionArray": [8, 0, 12, -49]}, {})
        for bad in ({"versionArray": [8, 1, 12, 0]}, {"versionArray": [8, 0, False, 0]},
                    {"version": "8.0.120"}, {"version": "8.0.1"}, {"bits": 0}, {"debug": 1},
                    {"storageEngines": []}, {"storageEngines": ["valid", None]}, {"modules": "none"},
                    {"maxBsonObjectSize": Long(2**24 + 1)}):
            env = {}
            with self.assertRaises(Violation):
                check(expected, {**value, **bad}, env)
            self.assertFalse(env)

    def test_only_the_requested_connection_is_described(self):
        auth = {"authenticatedUsers": [], "authenticatedUserRoles": []}
        record = {"resource": {"db": "accounts"}, "actions": ["find"]}
        extended = {**auth, "authenticatedUserPrivileges": [record]}
        ordinary = diagnostic({"connectionStatus": 1}).expect
        detailed = diagnostic({"connectionStatus": 1, "showPrivileges": True}).expect
        check(ordinary, {"ok": 1, "authInfo": auth}, {})
        check(detailed, {"ok": 1, "authInfo": extended}, {})
        for pattern, reply in ((ordinary, extended), (detailed, auth),
                               (ordinary, {**auth, "authenticatedUsers": [{"user": "unknown"}]}),
                               (detailed, {**auth, "authenticatedUserPrivileges": [{"actions": []}]})):
            with self.assertRaises(Violation):
                check(pattern, {"ok": 1, "authInfo": reply}, {})
        with self.assertRaises(Unsupported):
            diagnostic({"connectionStatus": 1, "showPrivileges": 1})

    def test_command_membership_and_variable_length_lists(self):
        expected = diagnostic({"listCommands": 1}).expect
        check(expected, {"ok": 1, "items": list(expected.required)}, {})
        check(expected, {"ok": 1, "commands": {k: {} for k in expected.required}}, {})
        with self.assertRaises(Violation):
            check(expected, {"ok": 1, "items": list(expected.required[:-1])}, {})
        with self.assertRaises(ValueError):
            list(contract.handles(Elements(Bind("new", Kind.NONEMPTY))))
        with self.assertRaises(Violation):
            check(Elements(Bind("new", Kind.NONEMPTY)), ["x"], {})
