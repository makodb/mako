"""Pin the environment list separately from the applicable checks."""

import re
import unittest

import deployment_scope as scope
import matrix
from mongo80 import owners, replica, reshard_recovery, voters
from mongo80.terms import Step, fail, ok
import sources


class CommandScope(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.records = {item["command"]: item["deployments"] for item in sources.rows("commands")}

    def test_general_edition_lists_do_not_override_conditions(self):
        self.assertEqual(len(self.records), 161)
        self.assertEqual(sum(item["selfManagedListed"] for item in self.records.values()), 156)
        for name in scope.AUDIT:
            item = self.records[name]
            self.assertTrue(item["selfManagedListed"])
            self.assertEqual(item["scope"], "Enterprise auditing")
            self.assertTrue(item["specificEvidence"][0].startswith("manual/core/auditing.txt#"))
        for name in scope.TRANSITIONS:
            item = self.records[name]
            self.assertEqual(item["scope"], "config server transition")
            self.assertEqual(len(item["specificEvidence"]), 2)
        for name in ("getLastError", "shardConnPoolStats", "unsetSharding"):
            self.assertEqual(self.records[name]["scope"], "removed")
        self.assertEqual(self.records["unsetSharding"]["atlasNotice"], "all tiers")
        self.assertEqual(self.records["createSearchIndexes"]["atlasNotice"], "Atlas only")
        self.assertEqual(self.records["insert"]["scope"], "self-managed")
        self.assertEqual(self.records["insert"]["atlasNotice"], "all tiers")

    def test_fragment_and_literal_include_are_both_traceable(self):
        for name in scope.SUFFIX_REVIEW:
            record = self.records[name]
            self.assertEqual(record["atlasNotice"], "unsupported on M0 and Flex")
            mixed, = [f for f in record["fragments"] if f["include"].endswith(".txt")]
            self.assertTrue(mixed["directive"].startswith(f"manual/reference/command/{name}.txt#L"))
            self.assertEqual(mixed["locations"], ["manual/includes/fact-environments-atlas-support-no-free.rst#L3"])
        for name, notice in (("find", "limited on M0 and Flex"), ("killOp", "limited"),
                             ("addShard", "unsupported"), ("unshardCollection", "unsupported on M0 and Flex"),
                             ("refineCollectionShardKey", "unsupported on M10+"), ("applyOps", "unspecified")):
            self.assertEqual(self.records[name]["atlasNotice"], notice)
        manifest = sources.manifest()
        for record in self.records.values():
            citations = [ref for item in record["fragments"] for ref in (item["directive"], *item["locations"])]
            for source in citations + record["specificEvidence"]:
                path, line = source.rsplit("#L", 1)
                self.assertIn(path, manifest)
                self.assertTrue(re.fullmatch("[1-9][0-9]*", line))

    def test_reject_unreviewed_alias_and_changed_fragment(self):
        path = "manual/reference/command/example.txt"
        included = "manual/includes/fact-environments-onprem-only.rst"
        docs = {path: ".. include:: /includes/fact-environments-onprem-only.rst",
                included: "MongoDB Enterprise\nMongoDB Community"}
        self.assertTrue(scope.extract(docs, path, None)["selfManagedListed"])
        with self.assertRaisesRegex(ValueError, "deployment evidence"):
            scope.extract({**docs, included: "MongoDB Enterprise"}, path, None)
        with self.assertRaisesRegex(ValueError, "unreviewed environment include"):
            scope.extract({**docs, path: docs[path].replace(".rst", ".txt")}, path, None)

    def test_an_ordinary_success_cannot_claim_a_gated_service(self):
        for name in (*scope.ATLAS_SEARCH, *scope.AUDIT, *scope.TRANSITIONS, "getLastError"):
            request = Step((), {name: 1}, ok())
            site = {"history": "probe", "step": 1, "profile": "standalone"}
            with self.assertRaises(ValueError):
                scope.bind(name, self.records[name], [(request, site)], matrix.outcome)
        request = Step((), {"getAuditConfig": 1}, fail(59))
        bound = scope.bind("getAuditConfig", self.records["getAuditConfig"], [(request, site)], matrix.outcome)
        self.assertEqual(bound["outcomesByProfile"], {"standalone": {"error": {"count": 1, "example": site}}})

    def test_transition_requires_a_router_endpoint(self):
        name = "transitionFromDedicatedConfigServer"
        args = ((), {name: 1}, ok())
        recovery = {"history": reshard_recovery.NAME, "step": 1, "profile": replica.VOTERS}
        routed = {"history": "probe", "step": 1, "profile": replica.SHARDS}
        proxy = voters.MemberStep(*args, via="router")
        for step, site in [(proxy, recovery), (Step(*args), routed)]:
            scope.bind(name, self.records[name], [(step, site)], matrix.outcome)
        for step, site in [(voters.MemberStep(*args), recovery), (proxy, {**recovery, "history": "other"}),
                           (Step(*args, on_member=True), routed), (owners.DataStep(*args), routed)]:
            with self.assertRaisesRegex(ValueError, "unexpected direct"):
                scope.bind(name, self.records[name], [(step, site)], matrix.outcome)
