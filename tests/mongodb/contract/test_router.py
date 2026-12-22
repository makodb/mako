from contextlib import nullcontext
from dataclasses import replace
from pathlib import Path
import unittest
from unittest.mock import Mock, call, patch

import bsoncodec
import contract
import driver
from mongo80 import replica, routing
from mongo80.terms import Violation, check, resolve
import run
import targets
import wire


class RouterTests(unittest.TestCase):
    member = "localhost:20173"
    connection = replica.SET_NAME + "/" + member
    env = {"member": member, "configConnection": connection}

    def test_single_config_server_must_precede_router_start(self):
        plan = routing.bootstrap()
        self.assertEqual([s.on_member for s in plan.steps], [True] * 4 + [False] * 4)
        first, ready, config, version, hello, before, transition, after = plan.steps
        command = resolve(first.request, self.env)["replSetInitiate"]
        self.assertEqual(command, {"_id": replica.SET_NAME, "members": [{"_id": 0, "host": self.member}],
                                   "configsvr": True})
        check(config.expect, {"ok": 1, "config": command}, dict(self.env))
        with self.assertRaises(Violation):
            check(config.expect, {"ok": 1, "config": {**command, "configsvr": False}}, dict(self.env))
        with self.assertRaises(Violation):
            check(version.expect, {"ok": 1, "featureCompatibilityVersion": {"version": "7.0"}}, {})
        self.assertEqual(transition.command, "transitionFromDedicatedConfigServer")
        self.assertIsNotNone(ready.pending)
        with self.assertRaises(Violation):
            check(hello.expect, {"ok": 1, "isWritablePrimary": True, "maxWireVersion": 25}, {})
        empty = {"ok": 1, "shards": []}
        check(before.expect, empty, dict(self.env))
        with self.assertRaises(Violation):
            check(after.expect, empty, dict(self.env))

    def test_exact_membership_and_inverse_maps(self):
        shard = {"_id": "config", "host": self.connection, "state": 1}
        check(routing.listing().expect, {"ok": 1, "shards": [shard]}, dict(self.env))
        for wrong in ([shard, shard], [{**shard, "host": self.member}], [{**shard, "_id": "other"}]):
            with self.assertRaises(Violation):
                check(routing.listing().expect, {"ok": 1, "shards": wrong}, dict(self.env))
        maps = {"ok": 1, "map": {"config": self.connection}, "hosts": {self.member: "config"},
                "connStrings": {self.connection: "config"}}
        check(routing.address_map().expect, maps, dict(self.env))
        for key in ("map", "hosts", "connStrings"):
            with self.assertRaises(Violation):
                check(routing.address_map().expect, {**maps, key: {**maps[key], "other": "config"}}, dict(self.env))

    def test_independent_client_and_server_selections_get_their_own_setup(self):
        cases = contract.compile_plans("router")
        for name in ("route_member", "driver-router", "driver-routed_crud"):
            selection = run.selected("router", name)
            self.assertEqual([p.name for p in selection], [replica.ROUTER_INIT, name])
            self.assertEqual(list(run.deployments(selection)), [(replica.ROUTER, selection)])
        with self.assertRaisesRegex(ValueError, "router setup"):
            list(run.deployments(cases[2:]))
        self.assertEqual(run.selected("router", "route_standalone"), [next(routing.standalone())])

    def test_endpoint_routing_and_failed_startup_block(self):
        plan = routing.bootstrap()
        report = {"failures": [], "passedSteps": 0, "passedHistories": 0}
        deployment = Mock(profile=replica.ROUTER, port=20173, router_port=21233)
        with patch.object(wire, "connect", side_effect=lambda port: nullcontext(port)) as connect, patch.object(
                wire, "exchange") as exchange:
            run.execute("memory", [plan], deployment, report, None)
            self.assertEqual(connect.call_args_list, [call(20173), call(21233)])
            self.assertEqual([args.args[0] for args in exchange.call_args_list], [20173] * 4 + [21233] * 4)
            self.assertEqual(exchange.call_args.args[3], self.env)
        with patch.object(wire, "connect"), patch.object(wire, "exchange", side_effect=Violation("init")), patch(
                "builtins.print"):
            run.execute("memory", [plan, next(routing.histories())], deployment, report, None)
            self.assertEqual(report["blocked"], ["route_identity"])

    def test_only_the_private_config_member_can_be_addressed(self):
        plan = next(routing.standalone())
        step = replace(plan.steps[0], on_member=True)
        with self.assertRaisesRegex(ValueError, "invalid config member request"):
            contract.validate([replace(plan, steps=(step,))], contract.rulebook())
        setup = routing.bootstrap()
        with self.assertRaisesRegex(ValueError, "config server bootstrap"):
            contract.validate([replace(setup, steps=setup.steps[1:])], contract.rulebook())

    def test_process_lifetime_and_driver_discovery(self):
        deployment = targets.Deployment("mongodb", Path("bin/mongod"), Path("temp"), replica.ROUTER)
        deployment.endpoint = targets.Endpoint(Mock(), 20173)
        with patch.object(targets, "mongos", return_value=nullcontext(21233)) as start:
            for _ in range(2):
                self.assertEqual(deployment.router_port, 21233)
            start.assert_called_once_with(Path("bin/mongos"), Path("temp"), deployment.endpoint, controls=False)
            deployment.stack.close()
        with patch.object(driver.subprocess, "run", return_value=Mock(returncode=5, stderr=b"")) as invoke:
            with self.assertRaisesRegex(ValueError, "adapter exited"):
                driver.invoke("driver", 21233, next(routing.clients()))
            self.assertIn("127.0.0.1:21233/?directConnection=false", invoke.call_args.args[0][1])

    def test_routed_crud_preserves_selected_fields_and_effects(self):
        for explicit in (False, True):
            plan = routing.application(explicit)
            self.assertEqual(plan.steps[1].request.get("primaryShard"), "config" if explicit else None)
            reads = [s.expect.fields["cursor"].fields["firstBatch"] for s in plan.steps if s.command == "find"]
            if explicit:
                self.assertEqual(reads[0], reads[1])
            self.assertEqual(reads[-1], [{"_id": 1, "v": 1}, {"_id": 2, "v": 7}])

    def test_shutdown_does_not_discard_a_completed_verdict(self):
        plans = [routing.bootstrap()]
        report = {"passedSteps": 8, "failures": [], "blocked": []}
        with patch.object(targets, "server") as mock, patch("builtins.print"), patch.object(run, "execute"):
            mock.return_value.__exit__.side_effect = RuntimeError("private teardown logs")
            run.run_group("durable", None, replica.ROUTER, plans, report, None)
        self.assertEqual(report["passedSteps"], 8)
        self.assertEqual(report["failures"][0]["type"], "shutdown")
        self.assertNotIn("private teardown logs", str(report))

    def test_decoder_failure_is_attributed_to_the_correct_call(self):
        plan = next(routing.clients())
        payload = bsoncodec.encode({"config": "member"})[4:-1]
        duplicate = bsoncodec.i32(5 + 2 * len(payload)) + 2 * payload + b"\x00"
        with self.assertRaisesRegex(Violation, "duplicate BSON key"):
            bsoncodec.decode(duplicate)
        result = Mock(returncode=0, stdout=bsoncodec.encode({}) + duplicate)
        report = {"failures": [], "passedSteps": 0, "passedHistories": 0}
        deployment = Mock(profile=replica.ROUTER, port=20173, router_port=21233)
        with patch.object(driver.subprocess, "run", return_value=result), patch("builtins.print"):
            run.execute("durable", [plan], deployment, report, "adapter")
        failure, = report["failures"]
        self.assertEqual((failure["step"], failure["command"]), (2, "listShards"))
        self.assertEqual(report["passedSteps"], 0)
        reviewed = contract.mandatory_reviews(contract.compile_plans("router"), contract.rulebook())
        self.assertEqual(set(reviewed), {"route.map", "client.router_map"})
