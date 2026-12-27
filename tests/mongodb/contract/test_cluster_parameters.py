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
        for step in (self.s.set({cp.LIMIT: 0}, db="other"),
                     self.s.set({cp.IMAGES: "100 seconds"}), self.s.get(cp.LIMIT, db="other")):
            check(step.expect, {"ok": 0, "code": 2}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})
        self.verify(self.s.get("*"), self.images, self.limit)

    def test_compound_write_requires_one_effect_on_success_and_none_on_error(self):
        old = {"ok": 1, "clusterParameters": [self.limit, self.images]}
        new_limit = {**self.limit, "readOperations": Long(1000)}
        new_images = {**self.images, "preAndPostImages": {"expireAfterSeconds": "off"}}
        one = {"ok": 1, "clusterParameters": [new_limit, self.images]}
        other = {"ok": 1, "clusterParameters": [self.limit, new_images]}
        both = {"ok": 1, "clusterParameters": [new_limit, new_images]}
        for changes in ({cp.LIMIT: 1000, cp.IMAGES: "off"}, {cp.IMAGES: "off", cp.LIMIT: 1000}):
            write, read = self.s.pair(changes)
            for success, accepted, rejected in ((0, [old], [one, other, both]), (1, [one, other], [old, both])):
                env = {}
                check(write.expect, {"ok": success}, env)
                for reply in accepted:
                    check(read.expect, reply, env)
                for reply in rejected:
                    with self.assertRaises(Violation):
                        check(read.expect, reply, env)
            check(read.review.expect, old, {})
            with self.assertRaises(Violation):
                check(read.review.expect, one, {})
        with self.assertRaises(Unsupported):
            self.s.set({cp.LIMIT: 1000, cp.IMAGES: "off"})
        with self.assertRaises(Unsupported):
            self.s.pair({cp.LIMIT: 5000, cp.IMAGES: "off"})
        self.verify(self.s.get("*"), self.limit, self.images)

    def test_diagnostic_projection_excludes_the_hidden_query_settings_parameter(self):
        for flag in (True, False):
            step = self.s.get("*", omit=flag)
            self.assertIs(step.request["omitInFTDC"], flag)
            self.verify(step, self.limit, self.images, {"_id": "other"})
            with self.assertRaises(Violation):
                self.verify(step, self.limit, self.images, {"_id": "querySettings"})
        with self.assertRaises(Unsupported):
            self.s.get("*", omit=1)
        for step in cp.protected_setting().steps:
            if "cluster.protected" in step.rules and step.request[step.command] != "*":
                error = {"ok": 0, "code": 4, "errmsg": "not found", "codeName": "NoSuchKey"}
                check(step.expect, error, {})
                with self.assertRaises(Violation):
                    check(step.expect, {**error, "clusterParameters": []}, {})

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
        self.assertEqual(len(groups), 11)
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

    def test_only_the_standalone_can_omit_a_changed_timeout_timestamp(self):
        local = cp.Catalog(standalone=True)
        local.set({cp.LIMIT: 5000})
        row = {"_id": cp.LIMIT, "readOperations": Long(5000)}
        self.verify(local.get(cp.LIMIT), row)
        with self.assertRaises(Violation):
            self.verify(self.s.get(cp.LIMIT), row)
        for bad in ({"clusterParameterTime": 1}, {"clusterParameterTime": Timestamp(0)}, {"readOperations": 5000}):
            with self.assertRaises(Violation):
                self.verify(local.get(cp.LIMIT), {**row, **bad})

    def test_standalone_precondition_and_nested_command_body(self):
        for history in cp.standalones():
            hello, change, read, reset, again = history.steps
            writable = {"ok": 1, "isWritablePrimary": True}
            check(hello.expect, writable, {})
            for attrs in ({"isreplicaset": True}, {"setName": "rs"}, {"msg": "isdbgrid"}):
                with self.assertRaises(Violation):
                    check(hello.expect, {**writable, **attrs}, {})
            for step in (change, reset):
                self.assertEqual(step.review.rule, "cluster.standalone")
                check(step.expect, {"ok": 1}, {})
                with self.assertRaises(Violation):
                    check(step.review.expect, {"ok": 1}, {})
            self.assertNotEqual(read.expect, again.expect)
            self.assertEqual(change.request["$db"], "admin")
        two, _ = cp.Catalog().pair({cp.LIMIT: 5000, cp.IMAGES: 3600})
        message = wire.frame(1, wire.prepare_request(two.request))
        self.assertEqual(message[20], 0)
        self.assertEqual(wire.decode(message[21:]), {
            cp.SET: {cp.LIMIT: {"readOperations": 5000}, cp.IMAGES: {"preAndPostImages": {"expireAfterSeconds": 3600}}},
            "$db": "admin"})
        with self.assertRaises(Violation):
            check(two.review.expect, {"ok": 1}, {})
