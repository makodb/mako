from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import Mock

import contract
import driver
import run
import targets
from mongo80 import replica, routed_txn as model
from mongo80.terms import Long, Violation, check, resolve


class RoutedTransaction(unittest.TestCase):
    def test_two_independent_addresses_share_only_the_config_member(self):
        deployment = targets.Deployment("memory", None, None, replica.ROUTERS)
        deployment.endpoint = targets.Endpoint(Mock(), 21001, router_port=21002, second_router=21003)
        self.assertEqual(deployment.router_ports, (21002, 21003))
        plan = model.clients(True)[0]
        uri = driver.connection_string(deployment.router_ports, plan, None)
        self.assertIn("127.0.0.1:21002,127.0.0.1:21003/?directConnection=false", uri)
        for ports in ((21002, 21002), (0, 21002), (21002,), (21002, 21003, 21004), (True, 21002)):
            with self.assertRaisesRegex(ValueError, "two distinct"):
                driver.connection_string(ports, plan, None)
        for port in (None, 21001, 21002):
            deployment.endpoint.second_router = port
            with self.assertRaises(targets.StartupError):
                _ = deployment.router_ports

    def test_both_probes_are_required_before_the_two_seed_program(self):
        setup = model.bootstrap()
        self.assertTrue(all(isinstance(s, model.SecondRouter) for s in setup.steps[-2:]))
        for malformed in (replace(setup, profile=replica.ROUTER), replace(setup, steps=setup.steps[:-1])):
            with self.assertRaisesRegex(ValueError, "two-router"):
                contract.validate([malformed], contract.rulebook())
        with self.assertRaisesRegex(ValueError, "two-router"):
            list(run.deployment_groups([model.clients(True)[0]]))

    def test_latest_recovery_document_even_when_the_first_is_empty(self):
        for plan in model.histories():
            self.assertEqual(plan.profile, replica.ROUTER)
            body = [step for step in plan.steps if model.TOKEN in step.rules]
            self.assertIn(len(body), (3, 4))
            bindings = {}
            self.assertEqual(resolve(body[0].request["txnNumber"], {}), Long(1))
            for i, step in enumerate(body):
                slot = step.expect.fields["recoveryToken"]
                with self.assertRaises(Violation):
                    check(slot, [], bindings)
                check(slot, {"version": i} if i else {}, bindings)
            terminal, = [step for step in plan.steps if model.SEND in step.rules]
            self.assertEqual(resolve(terminal.request["recoveryToken"], bindings), {"version": len(body) - 1})

    def test_session_tracks_monitored_router_and_fresh_token(self):
        for plan in model.clients():
            pin = [step.expect.fields["value"] for step in plan.steps if model.OWNER in step.rules]
            self.assertEqual(pin[:4], [Long(0), Long(0), model.SERVER, model.SERVER])
            opening, middle, ending = [step for step in plan.steps if model.PIN in step.rules]
            self.assertEqual(pin[-1], model.SERVER if ending.command == "commitTransaction" else Long(0))
            id1 = opening.expect.fields["routerEvents"][0]["server"]
            id2 = middle.expect.fields["routerEvents"][0]["server"]
            bindings = {}
            check(id1, Long(3), bindings)
            with self.assertRaises(Violation):
                check(id2, Long(4), bindings)
            for i, s in enumerate((opening, middle)):
                check(s.expect.fields["routerEvents"][1].fields["recoveryToken"], {"v": i}, bindings)
            pattern = ending.expect.fields["events"][0]["command"].fields["recoveryToken"]
            check(pattern, {"v": 1}, bindings)
            with self.assertRaises(Violation):
                check(pattern, {"v": 0}, bindings)

    def test_unapproved_recovery_commands_do_not_compile(self):
        plan = deepcopy(model.histories()[0])
        end, = (s for s in plan.steps if model.SEND in s.rules)
        end.request["recoveryToken"] = {}
        with self.assertRaisesRegex(ValueError, "router transaction"):
            contract.validate([plan], contract.rulebook())
        client = model.clients()[0]
        with self.assertRaisesRegex(ValueError, "router transaction"):
            contract.validate([replace(client, profile="replica")], contract.rulebook(), "client")
