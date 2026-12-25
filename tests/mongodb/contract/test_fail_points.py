from contextlib import ExitStack
from dataclasses import replace
import json
import unittest
from unittest.mock import Mock, patch

import contract
import failpoint_target
from mongo80 import fail_points as model
from mongo80.terms import Long, Unsupported, Violation, check
import run
import sources


class ServerFaultTests(unittest.TestCase):
    def test_controls_are_absent_from_ordinary_deployments(self):
        cases = contract.compile_plans(model.SUITE)
        self.assertEqual(cases, list(model.histories()))
        self.assertEqual(len(cases), 19)
        for profile, group in run.deployments(cases):
            plan, = group
            self.assertEqual(profile, "standalone" if plan.name == "failpoint_default" else model.PROFILE)
            if profile == "standalone":
                check(plan.steps[1].expect, {"ok": 0, "code": 59, "errmsg": "unknown"}, {})
                with self.assertRaises(Violation):
                    check(plan.steps[1].expect, {"ok": 1, "count": Long(0)}, {})
        for plan in contract.compile_plans("all"):
            self.assertNotEqual(plan.profile, model.PROFILE)
            self.assertFalse(any(s.command == model.CONFIGURE for s in plan.steps))
        with ExitStack() as stack:
            for program in (replace(cases[-1], profile="standalone"), replace(cases[-1], steps=cases[-1].steps[:1])):
                with self.assertRaises(ValueError):
                    failpoint_target.Connections(stack, 27017, program)

    def test_invalid_duration_fails_the_worker_then_is_disabled(self):
        for negative in (False, True):
            plan = model.delay_syntax(negative=negative)
            on, worker, off, hello = plan.steps
            self.assertEqual([s.lane for s in plan.steps], ["control", "worker", "control", "worker"])
            data = on.request["data"]
            self.assertEqual(data["failCommands"], ["hello"])
            self.assertEqual("blockTimeMS" in data, negative)
            if negative:
                self.assertEqual(data["blockTimeMS"], -100)
            check(on.expect, {"ok": 1, "count": Long(0)}, {})
            check(worker.expect, {"ok": 0, "code": 72, "codeName": "InvalidOptions", "errmsg": "delay"}, {})
            check(off.expect, {"ok": 1, "count": Long(1)}, {})
            self.assertEqual(worker.request, hello.request)
            ready = {"ok": 1, "isWritablePrimary": True}
            check(hello.expect, ready, {})
            with self.assertRaises(Violation):
                check(worker.expect, ready, {})

    def test_insert_deadline_is_a_command_error_and_preserves_storage(self):
        plan = model.shorter_deadline()
        config, worker, entered, off, empty, written, final = plan.steps
        self.assertEqual(config.request["data"]["blockTimeMS"], 1000)
        self.assertEqual(worker.request["maxTimeMS"], 100)
        self.assertIsNone(worker.elapsed)
        self.assertEqual(entered.request["timesEntered"], 1)
        self.assertEqual(off.request["mode"], "off")
        self.assertEqual(empty.expect, model.rows())
        self.assertEqual(written.request, model.insert(2))
        self.assertEqual(final.expect, model.rows(2))
        check(worker.expect, {"ok": 0, "code": 50, "codeName": "MaxTimeMSExpired", "errmsg": "time"}, {})
        for bad in ({"ok": 1, "n": 1}, {"ok": 1, "n": 0, "writeErrors": [{"index": 0, "code": 50}]}):
            with self.assertRaises(Violation):
                check(worker.expect, bad, {})

    def test_test_command_authority_cannot_leak_to_an_ordinary_command(self):
        rules = contract.rulebook()
        example = rules["failpoint.configure"]
        for changes in ({"witness": "driver-model"}, {"commands": ["undeclared"]},
                        {"id": "another.test"}, {"layer": "client"},
                        {"evidence": ["manual/reference/command/ping.txt#L2"]}):
            with self.assertRaises(ValueError):
                contract.validate_rules(json.dumps([{**example, **changes}]), [], sources.manifest(), [])
        rules["failpoint.unused"] = {**example, "id": "failpoint.unused"}
        with self.assertRaisesRegex(ValueError, "unwitnessed"):
            contract.test_control_programs(rules)

    def test_unknown_actions_and_unsafe_delay_never_enter_a_history(self):
        for mode, options in [(True, {}), ({"times": 0}, {}), ({"skip": True}, {}),
                              ({"times": 2, "skip": 2}, {}), ("alwaysOn", {"unknown": 1}),
                              ("alwaysOn", {"blockConnection": True, "blockTimeMS": 900000})]:
            with self.assertRaises(Unsupported):
                model.Point("bad").configure(mode, failCommands=["ping"], **options)

    def test_count_is_cumulative_and_configuration_immune(self):
        point = model.Point("cumulative")
        point.configure({"times": 1}, failCommands=["ping", model.CONFIGURE], errorCode=2)
        self.assertFalse(point.match(model.CONFIGURE, model.CONTROL))
        self.assertFalse(point.match("insert", model.WORKER))
        self.assertTrue(point.match("ping", model.WORKER))
        self.assertFalse(point.match("ping", model.WORKER))
        point.configure("alwaysOn", failCommands=["find"], errorCode=2)
        self.assertFalse(point.match("ping", model.WORKER))
        self.assertTrue(point.match("find", model.OTHER))
        point.configure("off", errorCode=5)
        self.assertFalse(point.match("find", model.OTHER))
        check(point.steps[-1].expect, {"ok": 1, "count": Long(2)}, {})
        for wrong in (Long(0), 1, True):
            with self.assertRaises(Violation):
                check(point.steps[-1].expect, {"ok": 1, "count": wrong}, {})

    def test_dropped_write_is_distinct_from_concern_failure(self):
        cases = {p.name: p for p in model.histories()}
        concern = cases["failpoint_concern_insert"]
        step = concern.steps[2]
        expected = {"ok": 1, "n": 1, "writeConcernError": model.CONCERN, "errorLabels": [model.LABEL]}
        check(step.expect, expected, {})
        for broken in ({"n": 0}, {"ok": 0}, {"writeErrors": []}, {"errorLabels": []}):
            with self.assertRaises(Violation):
                check(step.expect, {**expected, **broken}, {})
        for plan, batch in ((concern, [{"_id": 1}]), (cases["failpoint_disconnect"], [])):
            read = plan.steps[-1]
            self.assertEqual(read.lane, model.CONTROL)
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], batch)

    def test_dropped_connection_requires_no_reply_octets(self):
        plan = next(p for p in model.histories() if p.name == "failpoint_disconnect")
        selected = plan.steps[1]
        for read in (b"", b"x", ConnectionResetError(), TimeoutError()):
            conn = Mock()
            conn.recv.side_effect = [read]
            with ExitStack() as stack, patch.object(failpoint_target.wire, "dispatch"):
                adapter = failpoint_target.Connections(stack, 27017, plan)
                adapter.connections[selected.lane] = conn
                if read == b"" or isinstance(read, ConnectionResetError):
                    adapter.check(2, selected)
                    self.assertNotIn(selected.lane, adapter.connections)
                else:
                    with self.assertRaises((Violation, TimeoutError)):
                        adapter.check(2, selected)

    def test_conflict_and_intervening_create_have_opposite_attribution(self):
        for concurrent in (False, True):
            plan = model.catalog_build(concurrent=concurrent)
            build, = (s for s in plan.steps if s.command == "createIndexes")
            self.assertEqual(build.start_before, 3 if concurrent else 0)
            self.assertEqual([s.command for s in plan.steps[-2:]], ["listIndexes", "listIndexes"])
            detail = {"ok": 1, "numIndexesBefore": 1, "numIndexesAfter": 2}
            check(build.expect, dict(detail, createdCollectionAutomatically=not concurrent), {})
            with self.assertRaises(Violation):
                check(build.expect, dict(detail, createdCollectionAutomatically=concurrent), {})
            first, *rest = plan.steps
            bad = replace(first, request={**first.request, "mode": {"times": True}})
            with self.assertRaisesRegex(ValueError, "unknown server test schedule"):
                failpoint_target.Connections(None, 27017, replace(plan, steps=(bad, *rest)))

    def test_threshold_is_not_an_invocation_count_and_survives_disable(self):
        single = model.catalog_build(concurrent=False).steps[3]
        phases = model.catalog_build(concurrent=True).steps
        release, disabled = phases[3], phases[5]
        for count in (1, Long(2), Long(17)):
            env = {}
            check(release.expect, {"ok": 1, "count": count}, env)
            check(disabled.expect, {"ok": 1, "count": count}, env)
            with self.assertRaises(Violation):
                check(disabled.expect, {"ok": 1, "count": count + 1}, env)
            if count != 1:
                with self.assertRaises(Violation):
                    check(single.expect, {"ok": 1, "count": count}, {})
        for bad in (True, 0, -1, 1.5):
            with self.assertRaises(Violation):
                check(release.expect, {"ok": 1, "count": bad}, {})

    def test_dispatch_precedes_wait_and_the_worker_stays_blocked_until_release(self):
        plan = model.catalog_build(concurrent=True)
        for early in (None, 2, 3):
            replies = [{"ok": 1, "count": 0}, {"ok": 1}, {"ok": 1}, {"ok": 1, "count": 1},
                       {"ok": 1, "numIndexesBefore": 1, "numIndexesAfter": 2}]
            worker, control = Mock(), Mock()
            ready = [([worker] if i == early else [], [], []) for i in (2, 3)]
            with (patch.object(failpoint_target.wire, "dispatch") as dispatch,
                  patch.object(failpoint_target.wire, "completion", side_effect=replies),
                  patch.object(failpoint_target.select, "select", side_effect=ready)):
                adapter = failpoint_target.Connections(None, 27017, plan)
                adapter.connections = {model.WORKER: worker, model.CONTROL: control}
                for i, step in enumerate(plan.steps[:5], 1):
                    if i == early:
                        with self.assertRaisesRegex(Violation, "worker replied"):
                            adapter.check(i, step)
                        break
                    adapter.check(i, step)
                if early is None:
                    self.assertFalse(adapter.pending)
                    self.assertEqual([(call.args[0], call.args[1]) for call in dispatch.call_args_list],
                                     [(control, 1), (worker, 5), (control, 2), (control, 3), (control, 4)])
