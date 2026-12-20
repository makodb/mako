import unittest

import contract
from mongo80.diagnostics import diagnostic
from mongo80.statistics import database, measurements, octets, populate, sample
from mongo80.terms import Bind, Elements, Kind, Long, Unsupported, Violation, check


class DiagnosticsTests(unittest.TestCase):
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
                 "freeStorageSize": 512, "indexFreeStorageSize": 2, "totalFreeStorageSize": 514}
        check(expected, value, {})
        for bad in ({"totalSize": 4096}, {"totalFreeStorageSize": 513}, {"storageSize": -1},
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
