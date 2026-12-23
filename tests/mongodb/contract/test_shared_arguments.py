from dataclasses import replace
import unittest

import contract
from mongo80 import shared_arguments as a
from mongo80.terms import Binary, Timestamp, Violation, check


class SharedArguments(unittest.TestCase):
    def test_shard_commit_marker_and_router_boundary(self):
        info, listing, routed = a.member_info().steps[-3:]
        self.assertEqual(info.review, listing.review)
        env = {"term": a.Long(4), "committed": Timestamp(21)}
        bare = {"ok": 1., "version": "8.0.38"}
        check(info.expect, bare, env)
        with self.assertRaises(Violation):
            check(info.review.expect, bare, {})
        valid = {**bare, "lastCommittedOpTime": {"ts": Timestamp(22), "t": a.Long(4)}}
        check(info.expect, valid, env)
        check(info.review.expect, valid, {})
        with self.assertRaises(Violation):
            check(routed.expect, valid, {})
        for time, term in ((20, 4), (23, 6)):
            with self.assertRaises(Violation):
                check(info.expect, {**bare, "lastCommittedOpTime": {"ts": Timestamp(time), "t": a.Long(term)}}, env)

    def test_times_can_only_echo_observed_values(self):
        plan = a.out_of_band()
        intro, echo, public = plan.steps
        self.assertTrue(intro.on_member and echo.on_member)
        self.assertFalse(public.on_member)
        for key in (a.CONFIG, a.TOPOLOGY):
            self.assertEqual(echo.request[key].name, intro.expect.fields[key].name)
            self.assertIn(key, public.expect.absent)
        valid = {"ok": 1, a.CLOCK: {"clusterTime": Timestamp(2), "signature": {
            "keyId": a.Long(0), "hash": Binary(bytes(20))}}}
        check(public.expect, valid, {})
        with self.assertRaises(Violation):
            check(public.expect, {**valid, a.TOPOLOGY: Timestamp(2)}, {})

    def test_audit_user_has_one_scoped_read_on_the_private_shard(self):
        plan, = (p for p in a.histories() if p.name == "shared_option_audit_user")
        seed, hello, read, ordinary = plan.steps
        self.assertTrue(hello.on_member and read.on_member)
        self.assertEqual((hello.command, read.command), ("hello", "find"))
        self.assertEqual(read.request[a.AUDIT][a.USER], {"user": "testUser", "db": "test"})
        self.assertFalse(seed.on_member or ordinary.on_member)
        self.assertNotIn(a.AUDIT, ordinary.request)
        self.assertEqual(ordinary.expect, read.expect)

    def test_malformed_roles_cannot_be_replaced_by_an_identity(self):
        plan = a.read("audit_empty", {a.AUDIT: {a.ROLES: []}})
        cmd = plan.steps[2]
        forged = replace(cmd, request={**cmd.request, a.AUDIT: {a.USER: {}}})
        with self.assertRaisesRegex(ValueError, "config member request"):
            contract.validate([replace(plan, steps=(*plan.steps[:2], forged, plan.steps[-1]))],
                              contract.rulebook())

    def test_direct_creation_keeps_strict_disabled_interpretation(self):
        _, _, insert, _, listing = a.creation(False).steps
        self.assertEqual(insert.review.rule, "shared.creation")
        with self.assertRaises(Violation):
            check(insert.review.expect, {"ok": 1, "n": 1}, {})
        self.assertEqual(listing.expect.fields["cursor"].fields["firstBatch"],
                         [{"name": a.shared.COLL, "type": "collection"}])
        self.assertFalse(listing.on_member)
