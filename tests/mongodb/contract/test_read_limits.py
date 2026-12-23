import unittest

from mongo80 import read_limits as limits
from mongo80.terms import Kind, Long, PendingSnapshot, Ref, Timestamp, Unsupported, Violation, check, resolve
import run


class ReadLimitTests(unittest.TestCase):
    def test_budget_inheritance_and_bypass(self):
        for command in ("find", "aggregate", "count", "distinct", "dbHash"):
            body = {command: "reports"} if command != "aggregate" else {command: "reports", "pipeline": []}
            self.assertIsNone(limits.effective(body, 0))
            self.assertEqual(limits.effective(body, 80), 80)
            self.assertIsNone(limits.effective(body, 80, bypass=True))
            for explicit, expected in ((0, None), (Long(25), 25), (5000, 5000)):
                for bypass in (False, True):
                    self.assertEqual(limits.effective({**body, "maxTimeMS": explicit}, 80, bypass=bypass), expected)

    def test_cluster_budget_excludes_writes(self):
        for body in ({"insert": "reports"}, {"update": "reports"}, {"delete": "reports"},
                     {"aggregate": "reports", "pipeline": [{"$match": {}}, {"$out": "copy"}]},
                     {"aggregate": "reports", "pipeline": [{"$merge": {"into": "copy"}}]}):
            self.assertIsNone(limits.effective(body, 80))
            self.assertEqual(limits.effective({**body, "maxTimeMS": 25}, 80), 25)

    def test_bounded_logical_timestamp(self):
        ref = Ref("base", Kind.LOGICAL_TIME)
        target = PendingSnapshot(ref)
        self.assertEqual(resolve(target, {"base": Timestamp((20 << 32) + 7)}), Timestamp((80 << 32) + 7))
        for env in ({}, {"base": 1}, {"base": Timestamp(0)}, {"base": Timestamp(2**64 - 1)}):
            with self.assertRaises(Violation):
                resolve(target, env)
        with self.assertRaises(Unsupported):
            PendingSnapshot(Ref("base"))

    def test_unissued_snapshot_never_returns_data_and_retains_the_original_prediction(self):
        for history in limits.probes():
            anchor, wait, reset, read, end = history.steps[-5:]
            self.assertIn("read_limit.unreached", wait.rules)
            self.assertEqual(wait.review.rule, "read_limit.wait")
            self.assertEqual(reset.request["setClusterParameter"]["defaultMaxTimeMS"]["readOperations"], 0)
            self.assertEqual(wait.command, read.command)
            self.assertEqual(wait.request["lsid"], anchor.request["lsid"])
            self.assertNotIn("afterClusterTime", wait.request["readConcern"])
            self.assertEqual(end.command, "endSessions")
            self.assertEqual(wait.request["readConcern"]["atClusterTime"].base.name,
                             read.request["readConcern"]["atClusterTime"].name)
            check(wait.review.expect, {"ok": 0, "code": 50, "errmsg": "timeout"}, {})
            missing = {"ok": 0, "code": 72, "codeName": "InvalidOptions", "errmsg": "future"}
            check(wait.expect, missing, {})
            for bad in ({"ok": 1}, {**missing, "cursor": {}}, {**missing, "values": []},
                        {**missing, "code": 50}, {**missing, "codeName": "MaxTimeMSExpired"}):
                with self.assertRaises(Violation):
                    check(wait.expect, bad, {})
            for bad in ({"ok": 1}, {"ok": 0, "code": 2, "errmsg": "bad time"},
                        {"ok": 0, "code": 50}, {"ok": 0, "code": 11601, "errmsg": "interrupted"}):
                with self.assertRaises(Violation):
                    check(wait.review.expect, bad, {})

    def test_unbounded_wait_never_scheduled(self):
        for configured, explicit in ((0, None), (80, 0), (80, True), (0, 10000)):
            with self.assertRaises(Unsupported):
                limits.schedule("find", configured, explicit)
        with self.assertRaises(Unsupported):
            limits.schedule("count", 80)

    def test_default_limit_requires_control_and_restores_result(self):
        groups = list(run.deployments(run.selected("read-limits", None)))
        self.assertEqual(len(groups), 19)
        for name in ("find", "aggregate", "distinct", "count"):
            h = limits.workload(name)
            _, start, unlimited, stop, control, configure, observe, timed, again, reset, last = h.steps
            self.assertEqual((start.request["profile"], stop.request["profile"]), (2, 0))
            self.assertEqual(unlimited.request["comment"], h.name)
            self.assertEqual(control.request["filter"], {"command.comment": h.name, "millis": {"$gte": 5}})
            self.assertNotIn("maxTimeMS", timed.request)
            self.assertEqual(again.request, {**timed.request, "maxTimeMS": 0})
            self.assertEqual(again.expect, unlimited.expect)
            self.assertEqual(configure.request["setClusterParameter"]["defaultMaxTimeMS"]["readOperations"], 1)
            self.assertEqual(reset.request["setClusterParameter"]["defaultMaxTimeMS"]["readOperations"], 0)
            self.assertEqual(observe.command, "getClusterParameter")
            self.assertEqual(last.command, "find")
            self.assertEqual(timed.review.rule, "read_limit.default")
            self.assertEqual(timed.expect, again.expect)
            with self.assertRaises(Violation):
                check(timed.expect, {"ok": 0, "code": 50, "errmsg": "expired"}, {})
            check(timed.review.expect, {"ok": 0, "code": 50, "errmsg": "expired"}, {})
            with self.assertRaises(Violation):
                check(timed.expect, {"ok": 0, "code": 11601, "errmsg": "interrupted"}, {})
            with self.assertRaises(Violation):
                check(control.expect, {"ok": 1, "cursor": {"id": Long(0), "firstBatch": []}}, {})

    def test_range_workload_has_one_matching_record(self):
        h = limits.workload("find")
        data = h.steps[0].request["documents"]
        matches = [row for row in data if sum(i > row["edge"] for i in range(row["upper"])) == 1023]
        self.assertEqual(matches, [{"_id": 0, "upper": 1024, "edge": 0}])
        self.assertEqual(h.steps[2].expect.fields["cursor"].fields["firstBatch"], matches)
        with self.assertRaises(Unsupported):
            limits.workload("dbHash")
        with self.assertRaises(Unsupported):
            limits.workload("find", configured=5000)

    def test_output_exempts_the_default_but_requires_explicit_time_and_readback(self):
        h = limits.authenticated("aggregate", writing=True)
        for i, step in enumerate(h.steps):
            if "client.limit_output" not in step.rules:
                continue
            read, abort, again = h.steps[i + 1:i + 4]
            self.assertEqual(read, again)
            self.assertEqual(abort.request["command"], {**step.request["command"], "maxTimeMS": 1})
            check(abort.expect.fields["reply"], {"ok": 0, "code": 50, "errmsg": "timeout"}, {})
            with self.assertRaises(Violation):
                check(abort.expect.fields["reply"], {"ok": 1}, {})
            expected = read.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
            stage = step.request["command"]["pipeline"][-1]
            self.assertEqual([d["_id"] for d in expected], [0] if "$out" in stage else [0, 91])
        self.assertEqual(sum("client.limit_output" in step.rules for step in h.steps), 2)

    def test_database_hash_checks_duration_and_identity_across_deadline_changes(self):
        h = limits.timed_hash()
        control, expired, longer, bypass, explicit, after = [
            s.expect.fields["reply"] for s in h.steps if s.command == "dbHash"]
        from mongo80.terms import Binary
        reply = {"ok": 1, "host": "local", "timeMillis": 5.0, "md5": "a" * 32,
                 "collections": {"measured": "b" * 32}, "uuids": {"measured": Binary(b"x" * 16, 4)}, "capped": []}
        env = {}
        for wrong in (True, 4.9, float("inf"), None):
            with self.assertRaises(Violation):
                check(control, {**reply, "timeMillis": wrong}, env)
            self.assertEqual(env, {})
        check(control, reply, env)
        for step in (expired, explicit):
            check(step, {"ok": 0, "code": 50, "errmsg": "expired"}, {})
            with self.assertRaises(Violation):
                check(step, reply, env)
        for step in (longer, bypass, after):
            check(step, {**reply, "timeMillis": 1}, env)
            for changed in ({"md5": "c" * 32}, {"collections": {"measured": "a" * 32}}, {"uuids": {}}):
                with self.assertRaises(Violation):
                    check(step, {**reply, **changed}, env)

    def test_real_driver_enforces_both_privilege_cases(self):
        for name in ("find", "aggregate", "distinct", "count"):
            history = limits.authenticated(name)
            timed, bypass, unlimited, short, reset, after = history.steps[-6:]
            longer = history.steps[-7]
            self.assertEqual(longer.request["command"], {**timed.request["command"], "maxTimeMS": 50000})
            self.assertEqual(longer.expect.fields["reply"], bypass.expect.fields["reply"])
            self.assertEqual([call.request.get("clientSlot", 0) for call in history.steps[-6:]], [1, 0, 1, 0, 0, 1])
            self.assertEqual([call.expect.fields["success"] for call in history.steps[-6:]],
                             [False, True, True, False, True, True])
            self.assertEqual(timed.request["command"], bypass.request["command"])
            self.assertEqual(unlimited.request["command"]["maxTimeMS"], 0)
            self.assertEqual(short.request["command"]["maxTimeMS"], 1)
            self.assertEqual(reset.request["command"]["setClusterParameter"]["defaultMaxTimeMS"]["readOperations"], 0)
            self.assertEqual(after.request, timed.request)
            self.assertEqual(after.expect.fields["reply"], bypass.expect.fields["reply"])
            for failed in timed, short:
                expected = failed.expect.fields["reply"]
                check(expected, {"ok": 0, "code": 50, "errmsg": "expired"}, {})
                with self.assertRaises(Violation):
                    check(expected, {"ok": 1, "n": 1}, {})
                with self.assertRaises(Violation):
                    check(expected, {"ok": 0, "code": 13, "errmsg": "denied"}, {})
