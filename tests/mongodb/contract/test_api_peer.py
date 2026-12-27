import unittest

import contract
import client_frames
import contract_export
import driver_model
import sources
import unified
import wire
from mongo80 import api_peer, client_batches, stable_client
from mongo80.terms import Unsupported, Violation, check
from test_client_compression import legacy


class ApiPeerTests(unittest.TestCase):
    def test_declared_and_legacy_handshake_never_interchange(self):
        for case in api_peer.CASES:
            pattern = client_batches.greeting(case)
            params = stable_client.api_fields(case.config)
            old = legacy({"isMaster": 1, "helloOk": True})
            doc = {"hello": 1, "helloOk": True, "$db": "admin", **params.fields}
            new = wire.frame(8, doc)
            check(pattern, client_frames.greeting(new if case.config else old), {})
            with self.assertRaises(Violation):
                check(pattern, client_frames.greeting(old if case.config else new), {})
            if case.config:
                for key in ("apiStrict", "apiDeprecationErrors"):
                    change = dict(doc)
                    if key in change:
                        del change[key]
                    else:
                        change[key] = False
                    with self.assertRaises(Violation):
                        check(pattern, client_frames.greeting(wire.frame(8, change)), {})
            else:
                bad = legacy({"isMaster": 1, "helloOk": True, "apiVersion": None})
                with self.assertRaises(Violation):
                    check(pattern, client_frames.greeting(bad), {})

    def test_peer_command_and_observation_require_the_same_declaration(self):
        for case in api_peer.CASES:
            plan, replies = case.compile()
            step = plan.steps[-1]
            event, = step.expect.fields["events"]
            cmd = {**event["command"].fields, "$db": api_peer.DATABASE}
            driver_model.verify_command(wire.frame(14, cmd), event, case.hello(), {}, (step.command,))
            for key in ("apiVersion", "apiStrict", "apiDeprecationErrors"):
                bad = {**cmd, key: None}
                with self.assertRaises(Violation):
                    driver_model.verify_command(wire.frame(14, bad), event, case.hello(), {}, (step.command,))
            self.assertEqual(step.expect.fields["success"], case.suite is None)
            self.assertEqual(bool(replies[0]["ok"]), case.suite is None)
        with self.assertRaises(Unsupported):
            api_peer.command({"ping": 1, "apiVersion": "1"}, {"version": "1"}, ())

    def test_private_commands_and_conditions_cannot_claim_deployments(self):
        registry = contract.rulebook()
        plans = contract.compile_plans("api-ping")
        self.assertEqual(len(plans), len(api_peer.CONFIGS))
        self.assertEqual({s.command for p in plans for s in p.steps}, {None, "ping"})
        cases = {case.name: case for case in api_peer.CASES if case.suite}
        self.assertEqual(len(cases), 4)
        for row in sources.rows("unified"):
            if row.get("history") not in cases:
                continue
            name = row["history"]
            case = cases[name]
            guards = {name: (row["suite"], row["testIndex"], case.parameters)}
            unified.validate_links([row], {}, {name}, guards)
            with self.assertRaisesRegex(ValueError, "conditional"):
                unified.validate_links([row], {name: "standalone"}, set(), guards)
            with self.assertRaisesRegex(ValueError, "conditional"):
                unified.validate_links([{**row, "fileRequirements": [{}]}], {}, {name}, guards)
            plan, replies = case.compile()
            published = contract_export.publish(plan, registry, case, replies)
            self.assertEqual(published["driverPeer"]["sourceParameters"], contract_export.term(case.parameters))
            self.assertEqual(published["driverPeer"]["handshake"], contract_export.term(case.greeting()))
            self.assertTrue(all(registry[key]["witness"] == "driver-model"
                                for call in plan.steps for key in call.rules))
            with self.assertRaises(Violation):
                check(plan.steps[-1].expect.fields["error"],
                      {"domain": "command", "code": replies[0]["code"], "message": replies[0]["errmsg"]}, {})
