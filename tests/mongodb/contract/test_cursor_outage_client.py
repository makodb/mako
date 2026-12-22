from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import Mock, patch

import contract
import driver
import run
from mongo80 import cursor_outage_client as model, partitions, replica
from mongo80.terms import Long, Violation, check


class ClientCursorOutage(unittest.TestCase):
    def test_each_program_checks_setup_and_flush_before_stopping_the_member(self):
        groups = list(run.deployments(run.selected(model.SUITE, None)))
        self.assertEqual(len(groups), 3)
        for _, (_, plan) in groups:
            node = Mock(profile=replica.SHARDS, router_port=22051, data_port=22052, port=22053)
            segments = run.cursor_clients(plan, node)
            setup, flush, app = model.segments(plan)
            self.assertEqual(next(segments), (node.router_port, setup))
            self.assertEqual(next(segments), (node.data_port, flush))
            node.transition_data.assert_not_called()
            self.assertEqual(flush.steps[0].request["command"], {"fsync": 1})
            self.assertEqual(next(segments), (node.router_port, app))
            node.transition_data.assert_called_once_with(restore=False)
            self.assertEqual(list(segments), [])
            self.assertEqual(setup.steps + flush.steps + app.steps, plan.steps)
            uri = driver.connection_string(node.router_port, app, None)
            self.assertIn("directConnection=false", uri)
            self.assertIn("socketTimeoutMS=120000", uri)
            with self.assertRaisesRegex(ValueError, "separate setup"):
                driver.connection_string(node.router_port, plan, None)

    def test_direct_flush_has_a_driver_supplied_replica_preference(self):
        for plan in model.histories():
            _, flush, _ = model.segments(plan)
            step, = flush.steps
            self.assertEqual(step.request["command"], {"fsync": 1})
            event = {"name": "fsync", "database": "admin"}

            def observed(extra):
                command = {"fsync": 1, **extra}
                return {"events": [{**event, "command": command}], "success": True, "reply": {"ok": 1}}

            pref = {"$readPreference": {"mode": "primaryPreferred"}}
            check(step.expect, observed(pref), {})
            for bad in ({}, {"$readPreference": {"mode": "primary"}},
                        {**pref, "writeConcern": {"w": 1}}, {**pref, "readConcern": {}}):
                with self.assertRaises(Violation):
                    check(step.expect, observed(bad), {})
            changed = deepcopy(plan)
            model.segments(changed)[1].steps[0].request["command"].update(pref)
            with self.assertRaisesRegex(ValueError, "invalid C cursor outage"):
                contract.verify_cursor_outage(changed)

    def test_failed_flush_prevents_the_application_and_interruption(self):
        plan = model.histories()[0]
        setup, flush, _ = model.segments(plan)
        node = Mock(profile=replica.SHARDS, router_port=22051, data_port=22052, port=22053)
        report = run.empty_counts()
        with patch("builtins.print"), \
                patch.object(driver, "invoke", side_effect=[[{} for _ in setup.steps], [{"success": False}]]) as invoke, \
                patch.object(run, "check_public_result", side_effect=[None] * len(setup.steps) + [Violation("flush")]):
            run.execute("durable", [plan], node, report, None)
        self.assertEqual(invoke.call_count, 2)
        node.transition_data.assert_not_called()
        self.assertEqual(report["failures"][0]["step"], len(setup.steps) + len(flush.steps))
        self.assertEqual(report["failures"][0]["command"], "fsync")

    def test_read_rows_and_the_two_cursor_markers_are_independently_required(self):
        app = model.segments(model.histories()[-1])[-1]
        start = app.steps[0].request
        db, coll = start["database"], start["collection"]
        rows = [partitions.row(key) for key in (-1, 20, 35)]
        self.assertTrue(start["opts"]["allowPartialResults"])
        env = {}
        for step, key, cmd, field, batch, handle in (
                (app.steps[2], "find", {"find": coll, "sort": {"_id": 1}, "filter": {},
                                         "batchSize": 2, "allowPartialResults": True}, "firstBatch", rows[:2], 82),
                (app.steps[5], "getMore", {"getMore": Long(82), "collection": coll, "batchSize": Long(2)},
                 "nextBatch", rows[2:], 0)):
            cursor = {"ns": db + "." + coll, "id": Long(handle), field: batch, "partialResultsReturned": True}
            event = {"name": key, "database": db, "command": cmd}
            reply = {"name": key, "reply": {"ok": 1, "cursor": cursor}}
            observation = {"advanced": True, "row": batch[0], "events": [event], "serverReplies": [reply]}
            wrong = deepcopy(observation)
            wrong["serverReplies"][0]["reply"]["cursor"].pop("partialResultsReturned")
            for bad in (wrong, {**observation, "row": rows[1]}, {**observation, "events": []}):
                with self.assertRaises(Violation):
                    check(step.expect, bad, env.copy())
            if key == "getMore":
                for extra in ({"allowPartialResults": True}, {"getMore": Long(44)}):
                    with self.assertRaises(Violation):
                        check(step.expect, {**observation, "events": [{**event, "command": {**cmd, **extra}}]}, env)
            check(step.expect, observation, env)
        self.assertEqual(env[model.ID.name], Long(82))
        check(app.steps[4].expect, {"advanced": True, "row": rows[1], "events": []}, env)
        check(app.steps[7].expect, {"advanced": False, "events": []}, env)
        check(app.steps[8].expect, {"failed": False, "events": []}, env)

    def test_denial_requires_a_server_error_and_silent_cursor_release(self):
        for plan in model.histories()[:2]:
            app = model.segments(plan)[-1]
            error, release = app.steps[-2:]
            good = {"events": [], "failed": True, "message": "unavailable", "reply": {"ok": 0, "code": 6}}
            check(error.expect, good, {})
            check(release.expect, {"events": []}, {})
            for bad in ({"failed": False}, {"reply": {}}, {"message": ""}, {"reply": {"ok": 1}}):
                with self.assertRaises(Violation):
                    check(error.expect, {**good, **bad}, {})

    def test_only_the_registered_profile_and_strict_bson_policy_can_interrupt(self):
        plan = deepcopy(model.histories()[-1])
        node = Mock(profile=replica.SHARDS, router_port=22051, data_port=22052, port=22053)
        with self.assertRaises(ValueError):
            next(run.cursor_clients(replace(plan, profile="standalone"), node))
        node.data_port = node.router_port
        with self.assertRaisesRegex(ValueError, "three distinct"):
            next(run.cursor_clients(plan, node))
        node.data_port = 22052
        app = model.segments(plan)[-1]
        app.steps[0].request["opts"]["allowPartialResults"] = 1
        for action in (lambda: driver.connection_string(22051, app, None),
                       lambda: next(run.cursor_clients(plan, node)),
                       lambda: contract.validate([plan], contract.rulebook(), "client")):
            with self.assertRaisesRegex(ValueError, "invalid C cursor outage"):
                action()
        node.transition_data.assert_not_called()
