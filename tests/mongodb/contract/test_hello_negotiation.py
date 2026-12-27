"""Connection-local handshake capabilities on OP_MSG."""

from dataclasses import replace
import unittest

import command_arguments
from mongo80 import hello_fields, member_discovery, replica
from mongo80.terms import Long, MessageWording, Unsupported, Violation, check


class Negotiation(unittest.TestCase):
    def test_standalone_and_router_both_keep_connection_identity(self):
        histories = hello_fields.negotiations()
        self.assertEqual(len(histories), 4)
        for plan in histories:
            plain, offer, hello = plan.steps
            spelling = command_arguments.spelling("hello", plain)
            self.assertEqual(list(plain.request), [spelling, "$db"])
            self.assertEqual(offer.request, {**plain.request, "helloOk": True})
            self.assertEqual(hello.request, {"hello": 1, "$db": "admin"})
            with self.assertRaises(ValueError):
                command_arguments.spelling("hello", replace(offer, request={"hello": 1}))
            role = {"msg": "isdbgrid"} if plan.profile == replica.ROUTER else {"readOnly": False}
            identity = {"ok": 1, "maxWireVersion": 25, "connectionId": Long(18), **role}
            legacy = dict(identity, ismaster=True)
            capable = dict(legacy, helloOk=True)
            modern = dict(identity, isWritablePrimary=True)
            env = {}
            for step, reply in zip(plan.steps, (legacy, capable, modern)):
                check(step.expect, reply, env)
            for step, reply in ((plain, capable), (offer, legacy), (offer, dict(capable, helloOk=1)),
                                (offer, dict(capable, helloOk=False)), (hello, dict(modern, connectionId=19)),
                                (hello, dict(modern, ismaster=True))):
                with self.assertRaises(Violation):
                    check(step.expect, reply, {} if step is plain else env)

    def test_error_identity_and_wording_follow_each_socket(self):
        steps = list(member_discovery.negotiate([{"_id": 1}]))
        self.assertEqual([s.command for s in steps], ["insert", "find", "hello", "hello",
                                                      "insert", "find", "insert", "find", "insert", "find",
                                                      "find", "find"])
        self.assertIn("helloOk", steps[2].expect.absent)
        self.assertTrue(steps[3].expect.fields["helloOk"])
        for start, modern in ((0, False), (4, True), (6, False), (8, True)):
            wanted, omitted = ("not primary", "not master") if modern else ("not master", "not primary")
            for i, (code, name) in enumerate(((10107, "NotWritablePrimary"), (13435, "NotPrimaryNoSecondaryOk"))):
                step = steps[start + i]
                self.assertEqual((step.via, step.fresh_client), ("passive", start == 6))
                self.assertNotIn("$readPreference", step.request)
                reply = {"ok": 0., "code": code, "codeName": name, "errmsg": wanted + " or secondary"}
                check(step.expect, reply, {})
                for change in ({"errmsg": omitted}, {"errmsg": wanted + " " + omitted}, {"errmsg": ""},
                               {"code": 14}, {"codeName": "other"}, {"ok": 1}):
                    with self.assertRaises(Violation):
                        check(step.expect, {**reply, **change}, {})
        self.assertNotIn("$readPreference", steps[-2].request)
        self.assertEqual(steps[-1].request["$readPreference"], {"mode": "secondary"})
        for phrases in (("", "some"), ("bad", "bad"), ("bad error", "error")):
            with self.assertRaises(Unsupported):
                MessageWording(*phrases)
