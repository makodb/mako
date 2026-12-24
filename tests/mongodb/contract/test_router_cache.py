import unittest
from contextlib import contextmanager
from dataclasses import replace
from unittest.mock import patch

import bsoncodec
import contract
import driver
import run
from mongo80 import command_directory, replica, router_cache as cache
from mongo80.terms import Violation, check


def result(step, pattern):
    event = {"name": step.command, "database": "admin", "command": step.request["command"]}
    auth = pattern.fields["reply"].fields["authInfo"].fields
    return {"events": [event], "success": True, "reply": {"ok": 1, "authInfo": auth}}


class RouterCacheTests(unittest.TestCase):
    def setUp(self):
        self.p = cache.history()
        self.poll = [s for s in self.p.steps if s.previous]

    def test_two_independent_clients_per_router(self):
        groups = list(run.deployments([command_directory.bootstrap(), self.p]))
        self.assertEqual(groups, [(replica.SECURE_ROUTER, [command_directory.bootstrap(), self.p])])
        for route in (0, 1):
            local = [s for s in self.p.steps if s.router == route]
            users = [(s.request.get("clientSlot", 0), s.request["username"]) for s in local if s.command is None]
            self.assertEqual(users, [(0, cache.ADMIN), (1, cache.READER)])
            self.assertEqual(sum("client.cache_edit" in s.rules for s in local), 8 if not route else 0)
            self.assertEqual(sum(s.command == "invalidateUserCache" for s in local), 4 if route else 0)
        self.assertEqual(len(self.poll), 4)
        self.assertEqual(self.p.refresh_seconds, 5)
        self.assertTrue(all(s.router == 1 and s.window == 15 for s in self.poll))

    def test_privileges_and_membership_are_separate_changes(self):
        on = (True, True)
        off = (True, False)
        none = (False, False)
        for s, old, new in zip(self.poll, (off, on, none, on), (on, none, on, off), strict=True):
            self.assertEqual(s.previous.fields["reply"], cache.identity(*old))
            self.assertEqual(s.expect.fields["reply"], cache.identity(*new))
            i = self.p.steps.index(s)
            immediate, ctrl, stable = self.p.steps[i + 1:i + 4]
            self.assertEqual(stable.expect, s.expect)
            self.assertIsNone(stable.previous)
            self.assertFalse(immediate.request["command"]["authorizedDatabases"])
            self.assertTrue(ctrl.request["command"]["authorizedDatabases"])
            self.assertIs(immediate.expect.fields["success"], new[1])
            self.assertTrue(ctrl.expect.fields["success"])
            if new[1]:
                check(immediate.expect.fields["reply"], {"ok": 1, "databases": []}, {})
            else:
                check(immediate.expect.fields["reply"], {"ok": 0, "code": 13, "errmsg": "no"}, {})

    def test_only_the_entire_previous_result_can_trigger_a_retry(self):
        s = self.poll[0]
        old, new = result(s, s.previous), result(s, s.expect)
        broken = {**old, "events": []}
        with patch("driver.time.sleep") as delay:
            for value in (new, broken):
                values = iter([old, value, new])
                self.assertIs(driver.refresh_cache(s, lambda: next(values)), value)
                self.assertEqual(next(values), new)
            self.assertEqual(delay.call_count, 2)
            with self.assertRaises(Violation):
                check(s.expect, broken, {})
        with patch("driver.time.monotonic", side_effect=[100, 116]):
            with self.assertRaisesRegex(Violation, "window elapsed"):
                driver.refresh_cache(s, lambda: new)
        with patch("driver.time.monotonic", side_effect=[100, 115]):
            with self.assertRaisesRegex(Violation, "window elapsed"):
                driver.refresh_cache(s, lambda: old)

    def test_dispatch_preserves_order_and_fresh_account_inputs(self):
        issued, secrets = [], {}

        @contextmanager
        def channel(binary, uri, local, request, *, action):
            self.assertIs(action, driver.refresh_cache)
            self.assertIn("&tls=true&tlsCAFile=ca.pem", uri)
            route = local.steps[0].router
            self.assertIn(f"127.0.0.1:{40100 + route}/", uri)
            pending = iter(enumerate(local.steps))

            def advance():
                index, step = next(pending)
                data = bsoncodec.decode(request(index))
                self.assertEqual(step.router, route)
                issued.append(step)
                if step.command == "createUser":
                    cmd = data["command"]
                    secrets[cmd["createUser"]] = cmd["pwd"]
                if step.command is None:
                    self.assertTrue(data["password"] == secrets[data["username"]])
                return step.command

            yield advance
            self.assertEqual(list(pending), [])

        with patch("driver._live_calls", channel):
            with driver.live_router_cache(None, (40100, 40101), self.p, "ca.pem") as advance:
                self.assertEqual([advance() for s in self.p.steps], [s.command for s in self.p.steps])
        self.assertEqual(issued, list(self.p.steps))
        self.assertEqual(len(set(secrets.values())), 2)

    def test_reject_changed_route_timing_and_login(self):
        s = self.poll[0]
        i = self.p.steps.index(s)
        changed = [replace(s, router=0), replace(s, window=True), replace(s, window=16),
                   replace(s, previous=s.expect), replace(s, request={**s.request, "clientSlot": 2})]
        for other in changed:
            plan = replace(self.p, steps=(*self.p.steps[:i], other, *self.p.steps[i + 1:]))
            with self.assertRaisesRegex(ValueError, "authenticated cache"):
                contract.validate([plan], {}, "client")
            with self.assertRaisesRegex(ValueError, "secure router"):
                list(run.deployments([command_directory.bootstrap(), plan]))
        with self.assertRaisesRegex(ValueError, "two interactive"):
            driver.invoke(None, 40100, self.p, trust="ca.pem")
        for ports, ca in (((1, 1), "ca.pem"), ((1, True), "ca.pem"), ((1, 2), None), (1, "ca.pem")):
            with self.assertRaisesRegex(ValueError, "two private"):
                with driver.live_router_cache(None, ports, self.p, ca):
                    self.fail("bad router pair accepted")
