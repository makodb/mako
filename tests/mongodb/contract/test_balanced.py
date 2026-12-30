from dataclasses import replace
import socket
import unittest
from urllib.parse import parse_qs, urlparse

from ports import listener as reserve_listener
import balance_proxy
import contract
import driver
import run
import wire
from mongo80 import balanced as model
from mongo80.terms import ObjectId, Violation, check


class BalancedEndpointTests(unittest.TestCase):
    def test_loopback_header_and_distribution(self):
        loopback = "127.0.0.1"
        bad = (("::1", 3), ("192.0.2.10", 4), (loopback, True), (loopback, 65536))
        for address in bad:
            with self.assertRaises(ValueError):
                balance_proxy.header(address, (loopback, 33))
        for members in ((), (1, 1), (True,), (22, 33, 44)):
            with self.assertRaises(ValueError), balance_proxy.listener(members):
                pass
        with reserve_listener() as a, reserve_listener() as b:
            for s in a, b:
                s.listen()
                s.settimeout(3)
            with balance_proxy.listener(tuple(s.getsockname()[1] for s in (a, b))) as port:
                for server in a, b, a:
                    with socket.create_connection((loopback, port), timeout=3) as client:
                        client.sendall(b"request")
                        with server.accept()[0] as upstream:
                            upstream.settimeout(3)
                            address = client.getsockname()[1]
                            header = f"PROXY TCP4 127.0.0.1 127.0.0.1 {address} {port}\r\n".encode()
                            self.assertEqual(wire.read_exact(upstream, len(header) + 7), header + b"request")
                            upstream.sendall(b"ok")
                            self.assertEqual(wire.read_exact(client, 2), b"ok")

    def test_distinct_routers_stable_identity_and_later_hello(self):
        p = model.connections()
        _, first, later, _, second, omitted, _, again = p.steps[:8]
        a, b = ObjectId(b"a" * 12), ObjectId(b"b" * 12)
        plain = {"ok": 1.0, "msg": "isdbgrid", "isWritablePrimary": True, "maxWireVersion": 25}
        env = {}
        check(first.expect, dict(plain, serviceId=a), env)
        for wrong in (a, None, b.data):
            with self.assertRaises(Violation):
                check(second.expect, dict(plain, serviceId=wrong), env)
        check(second.expect, dict(plain, serviceId=b), env)
        check(again.expect, dict(plain, serviceId=a), env)
        with self.assertRaises(Violation):
            check(again.expect, dict(plain, serviceId=b), env)
        for s in later, omitted, model.missing().steps[0]:
            check(s.expect, plain, env)
            with self.assertRaises(Violation):
                check(s.expect, dict(plain, serviceId=a), env)
        with self.assertRaises(Violation):
            check(p.steps[-1].expect, {"ok": 1.0, "connections": {"loadBalanced": 5}}, env)

    def test_callbacks_reference_the_negotiated_service(self):
        p = model.client()
        opts = parse_qs(urlparse(driver.connection_string(8111, p, None)).query)
        self.assertEqual(opts["loadBalanced"], ["true"])
        self.assertEqual(opts["directConnection"], ["false"])
        greeting, = p.steps[-2].expect.fields["greetings"]
        env = {}
        a, b = ObjectId(b"a" * 12), ObjectId(b"b" * 12)
        check(greeting, {"opcode": 2013, "name": "hello", "namespace": "admin",
                         "loadBalanced": True, "serviceId": a}, env)
        for step in p.steps[-2:]:
            for event in step.expect.fields["callbacks"]:
                key = "mongoc_apm_command_" + event["phase"] + "_get_service_id"
                check(event["calls"][key], a, env)
                for wrong in None, b:
                    with self.assertRaises(Violation):
                        check(event["calls"][key], wrong, env)

    def test_private_profile_uses_an_isolated_setup_per_case(self):
        plans = run.selected(model.SUITE, None)
        self.assertEqual(plans, [*model.wire_cases(), model.client()])
        self.assertEqual(list(run.deployment_groups(plans)),
                         [(model.PROFILE, [model.bootstrap(), p]) for p in plans[1:]])
        with self.assertRaisesRegex(ValueError, "missing private"):
            list(run.deployment_groups(plans[1:]))
        plan = model.missing()
        first, = plan.steps
        for wrong in (replace(first, via="normal"), replace(first, slot=False)):
            with self.assertRaisesRegex(ValueError, "balanced endpoint"):
                contract.validate([replace(plan, steps=(wrong,))], contract.rulebook(), "wire")
