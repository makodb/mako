from dataclasses import replace
import unittest

import contract
from mongo80 import cluster_parameters as cp, replica
from mongo80.terms import Long, Timestamp, Unsupported, Violation, check
import run
import wire


class ClusterParameterTests(unittest.TestCase):
    def setUp(self):
        self.s = cp.Catalog()
        self.s.set({cp.LIMIT: Long(5000)})
        self.s.set({cp.IMAGES: 100})
        self.limit = {"_id": cp.LIMIT, "readOperations": Long(5000), "clusterParameterTime": Timestamp(1 << 32)}
        self.images = {"_id": cp.IMAGES, "preAndPostImages": {"expireAfterSeconds": Long(100)}}

    @staticmethod
    def verify(step, *rows):
        check(step.expect, {"ok": 1, "clusterParameters": list(rows)}, {})

    def test_exact_projection_and_wildcard(self):
        extra = {"_id": "other"}
        exact = self.s.get([cp.LIMIT, cp.IMAGES])
        wildcard = self.s.get("*")
        for step in (exact, wildcard):
            self.verify(step, self.images, self.limit)
            self.verify(step, self.limit, self.images)
            for rows in ((self.limit,), (self.images,), (self.limit, self.limit, self.images),
                         (self.limit, self.images, {}), (self.limit, self.images, extra, extra)):
                with self.assertRaises(Violation):
                    self.verify(step, *rows)
        self.verify(wildcard, extra, self.images, self.limit)
        with self.assertRaises(Violation):
            self.verify(exact, extra, self.images, self.limit)
        with self.assertRaises(Violation):
            self.verify(self.s.get(cp.LIMIT), self.images, self.limit)

    def test_preserve_nested_type_and_timeout_width(self):
        for delta in ({"readOperations": 5000}, {"readOperations": Long(100)},
                      {"clusterParameterTime": 1}, {"clusterParameterTime": Timestamp(0)}):
            with self.assertRaises(Violation):
                self.verify(self.s.get(cp.LIMIT), {**self.limit, **delta})
        for wrong in ("off", True, 100.0, Long(99)):
            with self.assertRaises(Violation):
                self.verify(self.s.get(cp.IMAGES), {"_id": cp.IMAGES, "preAndPostImages": {"expireAfterSeconds": wrong}})
        with self.assertRaises(Violation):
            self.verify(self.s.get(cp.IMAGES), {"_id": cp.IMAGES, "expireAfterSeconds": 100})

    def test_rejection_preserves_both_settings(self):
        for step in (self.s.set({cp.LIMIT: 0, cp.IMAGES: "off"}), self.s.set({cp.LIMIT: 0}, db="other"),
                     self.s.set({cp.IMAGES: "100 seconds"}), self.s.get(cp.LIMIT, db="other")):
            check(step.expect, {"ok": 0, "code": 2}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})
        self.verify(self.s.get("*"), self.images, self.limit)

    def test_only_declared_inputs_enter_the_catalog(self):
        for invalid in ([], ["*"], [cp.LIMIT, cp.LIMIT], ["unknown"], "unknown", 1):
            with self.assertRaises(Unsupported):
                self.s.get(invalid)
        for invalid in ({}, {"other": 1}, {cp.LIMIT: True}, {cp.IMAGES: 0}, {cp.LIMIT: -1}):
            with self.assertRaises(Unsupported):
                self.s.set(invalid)
        self.verify(self.s.get("*"), self.limit, self.images)

    def test_private_setup_and_recovery(self):
        groups = list(run.deployments(run.selected("cluster-parameters", None)))
        self.assertEqual(len(groups), 9)
        for profile, group in groups:
            if profile == "standalone":
                self.assertEqual(len(group), 1)
                self.assertIn(group[0], list(cp.standalones()))
            else:
                self.assertEqual(len(group), 2)
                self.assertEqual(group[0].name, replica.SETUPS[profile])
                self.assertTrue(any(step.command == cp.SET for step in group[1].steps))
        history = cp.recovery()
        self.assertTrue(history.steps[-2].reopen_before)
        self.assertFalse(history.steps[-2].preserve)
        self.verify(history.steps[-1], self.limit, self.images)
        invalid = replace(history, steps=history.steps[:-1])
        with self.assertRaisesRegex(ValueError, "replica recovery"):
            contract.validate([invalid], contract.rulebook())

    def test_driver_scope_and_last_read(self):
        calls = cp.permissions().steps[-5:]
        self.assertEqual([c.request.get("clientSlot", 0) for c in calls], [0, 1, 1, 0, 1])
        self.assertEqual([c.expect.fields["success"] for c in calls], [True, True, False, False, True])
        self.assertEqual(calls[1], calls[4])
        for c in calls[2:4]:
            expected = c.expect.fields["reply"]
            check(expected, {"ok": 0, "code": 13, "errmsg": "denied"}, {})
            with self.assertRaises(Violation):
                check(expected, {"ok": 0, "code": 2, "errmsg": "invalid"}, {})

    def test_standalone_precondition_and_nested_command_body(self):
        for history in cp.standalones():
            hello, change = history.steps
            writable = {"ok": 1, "isWritablePrimary": True}
            check(hello.expect, writable, {})
            for attrs in ({"isreplicaset": True}, {"setName": "rs"}, {"msg": "isdbgrid"}):
                with self.assertRaises(Violation):
                    check(hello.expect, {**writable, **attrs}, {})
            self.assertIn("cluster.standalone", change.rules)
            self.assertEqual(change.request["$db"], "admin")
        two = self.s.set({cp.LIMIT: 5000, cp.IMAGES: 3600})
        message = wire.frame(1, wire.prepare_request(two.request))
        self.assertEqual(message[20], 0)
        self.assertEqual(wire.decode(message[21:]), {
            cp.SET: {cp.LIMIT: {"readOperations": 5000}, cp.IMAGES: {"preAndPostImages": {"expireAfterSeconds": 3600}}},
            "$db": "admin"})
        with self.assertRaises(Violation):
            check(two.expect, {"ok": 1}, {})
