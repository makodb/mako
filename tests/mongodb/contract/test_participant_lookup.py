"""Shard participation, snapshot visibility and transaction decisions for $lookup."""

from dataclasses import replace
import unittest

import run
from mongo80 import owners, participant_lookup as lookup, transactions
from mongo80.terms import Long, Ref, Unsupported, Violation, check


def statements(plan, rule):
    return [s for s in plan.steps if rule in s.rules]


def results(plan):
    return [s.expect.fields["cursor"].fields["firstBatch"] for s in plan.steps if s.command == "aggregate"]


def amounts(rows):
    return [(r["amount"], r["items"][0]["rank"]) for r in rows]


class TransactionLookup(unittest.TestCase):
    def test_only_the_outside_join_observes_the_update(self):
        plan = lookup.routed("read")
        before, first, outside, repeated, committed = results(plan)
        self.assertEqual(first, before)
        self.assertEqual(repeated, before)
        self.assertEqual(outside, committed)
        self.assertEqual(amounts(first), [(10, 3), (10, 0)])
        self.assertEqual(amounts(outside), [(10, 8), (10, 0)])
        joins = statements(plan, "enlist.lookup")
        self.assertEqual(joins[0].request["readConcern"], {"level": "snapshot"})
        self.assertNotIn("readConcern", joins[1].request)
        token = statements(plan, "enlist.finish")[0].request["recoveryToken"]
        self.assertEqual(token.name, joins[-1].expect.fields["recoveryToken"].name)
        self.assertNotEqual(token.name, joins[0].expect.fields["recoveryToken"].name)

    def test_single_and_double_writers_and_abort(self):
        for name, local, remote in (("existing", 10, 6), ("writer", 13, 3), ("both", 13, 6), ("abort", 13, 6)):
            plan = lookup.routed(name)
            before, during, after = results(plan)
            self.assertEqual(amounts(during), [(local, remote), (10, 0)])
            self.assertEqual(after, before if name == "abort" else during)
            self.assertEqual(statements(plan, "enlist.finish")[0].command,
                             "abortTransaction" if name == "abort" else "commitTransaction")

    def test_catalog_residency_and_aggregate_share_the_same_shard(self):
        plan = lookup.internal()
        writes = statements(plan, "enlist.move")
        self.assertEqual(writes[0].request["to"], owners.SHARD)
        remote = [s for s in statements(plan, "partition.resident") if type(s) is owners.DataStep]
        for read in remote:
            batch = read.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual([r["_id"] for r in batch], [1, 7])
        step, = statements(plan, "enlist.internal")
        self.assertTrue(step.on_member)
        self.assertEqual(set(step.request["shardVersion"]), {"e", "v", "t"})
        self.assertEqual(step.request["readConcern"]["atClusterTime"], lookup.CLOCK)
        self.assertEqual(results(plan)[0], results(plan)[1])
        commits = statements(plan, "enlist.resolve")
        self.assertEqual(len(commits), 2)
        self.assertIs(type(commits[0]), owners.DataStep)
        self.assertTrue(commits[1].on_member)
        for commit in commits:
            for field in ("lsid", "txnNumber", "autocommit"):
                self.assertEqual(commit.request[field], step.request[field])

    def test_nonempty_participants_and_omissions(self):
        step, = statements(lookup.internal(), "enlist.internal")
        p = step.expect.fields[lookup.PARTICIPANTS]
        env = {lookup.TERM.name: Long(3)}
        entry = {"shardId": "east", "readOnly": True}
        check(p, [entry], env)
        check(p, [{**entry, "term": Long(3)}], env)
        for wrong in ([], [entry, entry], [{**entry, "term": Long(4)}], [{**entry, "term": 3}],
                      [{**entry, "readOnly": False}], [{**entry, "shardId": "config"}], [{"shardId": "east"}]):
            with self.assertRaises(Violation):
                check(p, wrong, env)
        external, = statements(lookup.routed("existing"), "enlist.lookup")
        self.assertTrue(set(lookup.INTERNAL) <= set(external.expect.absent))

    def test_contact_floor_and_exact_commit_types(self):
        for case, category in zip(lookup.CASES, ("singleShard", "readOnly", "singleWriteShard",
                                                "singleWriteShard", "twoPhaseCommit", None), strict=True):
            steps = statements(lookup.routed(case), "enlist.counters")
            self.assertEqual(len(steps), 3)
            counters = steps[-1].expect.fields["transactions"].fields
            for name, details in counters["commitTypes"].fields.items():
                self.assertEqual(details.fields["successful"].amount, int(category == name))
                self.assertEqual(details.fields["initiated"].amount, int(category == name))
            term = counters["totalContactedParticipants"]
            env = {term.previous.name: Long(9)}
            floor = 10 if case == "local" else 11
            for n in (floor, 20):
                check(term, Long(n), env)
            for n in (Long(floor - 1), floor, float(floor)):
                with self.assertRaises(Violation):
                    check(term, n, env)
            if category is None:
                self.assertIs(type(counters["totalParticipantsAtCommit"]), Ref)

    def test_selected_category_and_participant_floor_are_independent_of_global_counts(self):
        for case, outcome in zip(lookup.CASES, ("singleShard", "readOnly", "singleWriteShard",
                                                 "singleWriteShard", "twoPhaseCommit", None), strict=True):
            plan = lookup.routed(case)
            samples = [i for i, step in enumerate(plan.steps, 1)
                       if {"enlist.counters", "enlist.decision"}.intersection(step.rules)]
            self.assertEqual(len(samples), 4 if outcome else 3)
            for i in samples:
                self.assertEqual(run.independent_tail(plan, i), i != samples[0])
            self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), samples[-1]))
            if outcome is None:
                continue
            step, = statements(plan, "enlist.decision")
            self.assertEqual(samples[-2] + 1, samples[-1])
            env = {outcome + "successful": Long(4), "totalParticipantsAtCommit": Long(9)}

            def reply(category, successes, participants):
                types = {category: {"successful": successes}, "noShards": {"successful": Long(23)}}
                return {"ok": 1, "transactions": {"commitTypes": types, "totalParticipantsAtCommit": participants}}

            minimum = 10 if case == "local" else 11
            for n in (minimum, minimum + 3):
                check(step.expect, reply(outcome, Long(5), Long(n)), env)
            for args in ((outcome, Long(4), Long(minimum)), (outcome, Long(6), Long(minimum)),
                         (outcome, 5, Long(minimum)), (outcome, Long(5), Long(minimum - 1)),
                         (outcome, Long(5), minimum), ("other", Long(5), Long(minimum))):
                with self.assertRaises(Violation):
                    check(step.expect, reply(*args), env)
        with self.assertRaises(Unsupported):
            lookup.decision(1, "readOnly")
        with self.assertRaises(Unsupported):
            lookup.decision(2, "recoverWithToken")

    def test_internal_read_concern_probe_is_bracketed_on_the_same_member(self):
        plan = lookup.internal()
        probe, = statements(plan, "enlist.concern")
        index = plan.steps.index(probe)
        left, right = plan.steps[index - 1], plan.steps[index + 1]
        self.assertEqual(left, right)
        self.assertIn("enlist.resident", left.rules)
        self.assertIs(type(probe), type(left))
        self.assertEqual(probe.on_member, left.on_member)
        self.assertNotIn("readConcern", probe.request)
        self.assertEqual(left.request, {**probe.request, "readConcern": {"level": "local"}})
        self.assertEqual(probe.expect.fields["ok"].value, 0)

    def test_c_driver_join_uses_the_pinned_router_and_last_token(self):
        for case, ending in (("abort", "abortTransaction"), ("both", "commitTransaction")):
            plan = lookup.client(case)
            before, during, after = [s.expect.fields["rows"] for s in statements(plan, "client.enlist_lookup")]
            self.assertEqual(amounts(before), [(10, 3), (10, 0)])
            self.assertEqual(amounts(during), [(13, 6), (10, 0)])
            self.assertEqual(after, before if case == "abort" else during)
            calls = statements(plan, "client.router_pin")
            self.assertEqual([s.command for s in calls], ["update", "update", "aggregate", ending])
            tokens = []
            for i, call in enumerate(calls):
                fields = call.expect.fields
                request = fields["events"][0]["command"]
                started, ended = fields["routerEvents"]
                self.assertEqual(started["server"].name, "selectedRouter")
                self.assertEqual(ended.fields["server"].name, "selectedRouter")
                self.assertEqual(started["requestId"].name, ended.fields["requestId"].name)
                if i:
                    self.assertIs(type(started["server"]), Ref)
                    self.assertIn("readConcern", request.absent)
                else:
                    self.assertEqual(request.fields["readConcern"], {"level": "snapshot"})
                if call.command != ending:
                    self.assertIn("recoveryToken", request.absent)
                    tokens.append(ended.fields["recoveryToken"].name)
                else:
                    self.assertEqual(request.fields["recoveryToken"].name, tokens[-1])
            self.assertEqual(len(set(tokens)), 3)

    def test_foreign_collection_name_does_not_cross_database_boundary(self):
        m = transactions.Transactions("bad_lookup", databases={lookup.LOCAL: "one", lookup.FOREIGN: "two"})
        for name in m.databases:
            m.issue({"insert": name, "documents": [{"_id": 1, "code": 1}]})
        with self.assertRaisesRegex(Unsupported, "known foreign"):
            m.issue(lookup.join())
