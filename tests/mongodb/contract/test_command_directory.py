"""Sorted command descriptors and the first-user transition."""

from dataclasses import replace
import unittest

import contract
import run
from mongo80 import command_directory as listing, replica
from mongo80.terms import FreshPassword, Violation, check


def sample():
    greeting = {"help": "greeting", "secondaryOk": True, "adminOnly": False, "requiresAuth": False}
    return {"find": {"apiVersions": ["1"], "deprecatedApiVersions": []}, "hello": dict(greeting),
            "insert": {"requiresAuth": True}, "isMaster": dict(greeting), "listCommands": {"requiresAuth": False},
            "ping": {}, "serverStatus": {"apiVersions": [], "deprecatedApiVersions": []}}


class DirectoryTests(unittest.TestCase):
    def test_descriptor_order_and_membership(self):
        expected = listing.directory().expect
        commands = sample()
        check(expected, {"ok": 1, "commands": commands}, {})
        check(expected, {"ok": 1, "commands": {**commands, "zExtension": {"extra": 1}}}, {})
        for wrong in (list(commands), dict(reversed(list(commands.items()))),
                      {**commands, "zExtension": []}, {"": {}, **commands}, {"hello": commands["hello"]}):
            with self.assertRaises(Violation):
                check(expected, {"ok": 1, "commands": wrong}, {})
        with self.assertRaises(Violation):
            check(expected, {"ok": 1, "items": commands}, {})
        for missing in commands:
            with self.assertRaises(Violation):
                check(expected, {"ok": 1, "commands": {k: v for k, v in commands.items() if k != missing}}, {})
        for retired in (*listing.REMOVED, "configureFailPoint"):
            with self.assertRaises(Violation):
                check(expected, {"ok": 1, "commands": dict(sorted({**commands, retired: {}}.items()))}, {})

    def test_greeting_flags_require_boolean_values_and_correct_polarity(self):
        expected = listing.directory().expect
        for name in "hello", "isMaster":
            for key in "help", "adminOnly", "secondaryOk", "requiresAuth":
                commands = sample()
                del commands[name][key]
                with self.assertRaises(Violation):
                    check(expected, {"ok": 1, "commands": commands}, {})
                commands[name][key] = 0
                with self.assertRaises(Violation):
                    check(expected, {"ok": 1, "commands": commands}, {})
        for name in "hello", "isMaster", "listCommands", "insert":
            commands = sample()
            commands[name]["requiresAuth"] = name != "insert"
            with self.assertRaises(Violation):
                check(expected, {"ok": 1, "commands": commands}, {})
        for name, field, value in (("find", "apiVersions", []), ("find", "deprecatedApiVersions", ["1"]),
                                   ("serverStatus", "apiVersions", ["1"]), ("serverStatus", "deprecatedApiVersions", 1)):
            commands = sample()
            commands[name][field] = value
            with self.assertRaises(Violation):
                check(expected, {"ok": 1, "commands": commands}, {})

    def test_first_user_is_not_a_login(self):
        p = listing.anonymous()
        _, before, first, seed, identity, denied, second, repeated = p.steps
        self.assertEqual(first, second)
        self.assertEqual(denied, repeated)
        self.assertEqual(before.request, denied.request)
        self.assertIs(type(seed.request["pwd"]), FreshPassword)
        self.assertEqual(identity.command, "connectionStatus")
        check(before.expect, {"ok": 1, "databases": []}, {})
        check(denied.expect, {"ok": 0, "code": 13, "errmsg": "denied"}, {})
        for bad in ({"ok": 1, "databases": []}, {"ok": 0, "code": 59, "errmsg": "unknown"}):
            with self.assertRaises(Violation):
                check(denied.expect, bad, {})
        client = listing.anonymous_client()
        self.assertEqual([s.command for s in client.steps], [s.command for s in p.steps[1:]])
        self.assertEqual([s.expect.fields["success"] for s in client.steps], [True] * 4 + [False, True, False])
        self.assertEqual(client.steps[2].expect.fields["events"][0]["command"], {})
        for i, call in enumerate(client.steps, 1):
            self.assertEqual(call.expect.fields["reply"], p.steps[i].expect)
        with self.assertRaisesRegex(ValueError, "account projection"):
            contract.validate([replace(p, steps=p.steps[:-1])], contract.rulebook())

    def test_pre_auth_shared_setup_is_never_reused(self):
        plans = run.selected(listing.SUITE, None)
        self.assertEqual(set(p.profile for p in plans), {"standalone", "replica", replica.ROUTER, *listing.SECURED})
        cases = [group for name, group in run.deployments(plans) if name == "secure"]
        self.assertEqual([len(group) for group in cases], [1, 1])
        self.assertEqual({h[0].name for h in cases}, {"directory_anonymous", "driver-directory_anonymous"})
        for profile in replica.SECURE, replica.SECURE_ROUTER:
            groups = [group for name, group in run.deployments(plans) if name == profile]
            self.assertEqual(len(groups), 2)
            self.assertEqual(groups[0][0].name, replica.SETUPS[profile])
            self.assertEqual(groups[0][0], groups[1][0])
            self.assertEqual([p for _, p in groups], [listing.anonymous(profile), listing.anonymous_client(profile)])

    def test_direct_replica_call_and_router_discovery_use_distinct_commands(self):
        for p in (*listing.clients(), *(listing.anonymous_client(name) for name in listing.SECURED)):
            for s in p.steps:
                if s.command == "createUser":
                    self.assertEqual(s.expect.fields["events"][0]["command"], {})
                    continue
                event = s.expect.fields["events"][0]["command"]
                if p.profile in ("replica", replica.SECURE):
                    self.assertEqual(event.fields["$readPreference"], {"mode": "primaryPreferred"})
                    self.assertIn("client.secure_direct", s.rules)
                else:
                    self.assertIn("$readPreference", event.absent)
                self.assertNotIn("$readPreference", s.request["command"])

    def test_secure_router_binds_only_member_setup_to_the_config_endpoint(self):
        profile = replica.SECURE_ROUTER
        boot = listing.bootstrap()
        self.assertEqual([s.command for s in boot.steps], ["replSetInitiate", "hello"])
        self.assertTrue(all(s.on_member for s in boot.steps))
        self.assertIs(boot.steps[0].request["replSetInitiate"]["configsvr"], True)
        p = listing.anonymous(profile)
        self.assertTrue(all(not s.on_member for s in p.steps))
        self.assertEqual(p.steps[0].expect.fields["msg"], "isdbgrid")
        for wrong in (replace(boot, steps=boot.steps[:1]), replace(p, steps=p.steps[1:]),
                      replace(p, steps=tuple(replace(s, on_member=True) for s in p.steps))):
            with self.assertRaisesRegex(ValueError, "secure router"):
                list(run.deployments([boot, wrong]))
            with self.assertRaisesRegex(ValueError, "secure router"):
                contract.validate([wrong], contract.rulebook())
