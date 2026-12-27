"""Keep the bound transaction, malformed command and visibility checks inseparable."""

from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import transaction_observations as observations
from mongo80 import child_sessions as child, declared_transactions as cases
from mongo80.terms import Binary, Long, Number, Violation, check, same_pattern
import release_inputs


class TransactionDeclarations(unittest.TestCase):
    def test_single_start_field_and_original_commit(self):
        plans = list(cases.histories())
        self.assertEqual(len(plans), len(cases.START) + 6 * len(cases.TOKEN))
        for path, plan in zip(cases.START, plans[:8], strict=True):
            start, _, bad, empty, valid, finish, read, end = plan.steps
            self.assertTrue(same_pattern(start, child.start()) and same_pattern(end, child.end()))
            self.assertTrue(same_pattern(empty, child.read(plan.name, False)))
            self.assertTrue(same_pattern(read, child.read(plan.name, True)))
            self.assertEqual(finish.command, "commitTransaction")
            self.assertEqual(bad.expect.fields["ok"], Number(0))
            self.assertEqual(valid.request["lsid"], finish.request["lsid"])
            self.assertEqual(valid.request["txnNumber"], finish.request["txnNumber"])
            value, = release_inputs.occurrences(bad.request, path)
            self.assertEqual(value, "wrong" if path == "lsid.uid" else Binary(b"wrong"))
            repaired = deepcopy(bad.request)
            key = path.split(".")[0]
            repaired[key] = valid.request[key]
            self.assertEqual(repaired, valid.request)

    def decisions(self, action, probe, aborted):
        plan = cases.history(cases.TOKEN[0], action, probe=probe)
        _, _, insert, bad, empty, *tail = plan.steps
        finish, _, next_write, next_commit, _, _ = tail[-6:]
        token = insert.expect.fields["recoveryToken"]
        self.assertEqual(finish.request, {**bad.request, "recoveryToken": token})
        self.assertEqual(bad.expect.fields["ok"], Number(0))
        self.assertTrue(same_pattern(empty, child.read(plan.name, False)))
        for step in (next_write, next_commit):
            self.assertEqual(step.request["txnNumber"], Long(1))
            self.assertEqual(step.request["lsid"], insert.request["lsid"])
        self.assertEqual(next_commit.command, "commitTransaction")

        def batch(rows):
            return {"ok": 1, "cursor": {"id": Long(0), "ns": plan.name + "." + child.COLL, "firstBatch": rows}}

        missing = {"ok": 0, "code": 251, "errmsg": "missing"}
        outcomes = [missing if aborted else {"ok": 1}, batch([child.DOC] if action == "commit" and not aborted else [])]
        if probe:
            outcomes.insert(0, missing if aborted else batch([child.DOC]))
        sites = [(plan.name, i, step) for i, step in enumerate(plan.steps, 1) if observations.selected(step)]
        env, rows = {}, []
        for site, outcome in zip(sites, outcomes, strict=True):
            check(site[2].expect, outcome, env)
            rows.append(observations.sample(*site, outcome))
        return sites, rows, outcomes

    def test_surviving_and_aborted_are_disjoint_and_must_agree(self):
        for action in ("commit", "abort"):
            for probe in (False, True):
                for aborted in (False, True):
                    sites, rows, replies = self.decisions(action, probe, aborted)
                    _, _, opposite = self.decisions(action, probe, not aborted)
                    result = observations.summarize(rows, sites)
                    decision = "aborted" if aborted else "finished"
                    self.assertEqual(result["decisions"], {action + "Transaction." + decision: 1})
                    with self.assertRaises(Violation):
                        check(sites[-2][2].expect, {"ok": 0, "code": 72, "errmsg": "other"}, {})
                    if not probe and action == "abort":
                        continue
                    with self.assertRaises(Violation):
                        env = {}
                        for (_, _, step), value in zip(sites, replies[:-2] + opposite[-2:-1] + replies[-1:], strict=True):
                            check(step.expect, value, env)

    def test_report_rejects_missing_swapped_and_contradictory_observations(self):
        sites, rows, _ = self.decisions("commit", True, True)
        for bad in (rows[1:], rows + rows[-1:], list(reversed(rows)), [{**rows[0], "step": True}, *rows[1:]],
                    [rows[0], {**rows[1], "outcome": "finished"}, rows[2]],
                    [*rows[:2], {**rows[2], "outcome": "published"}]):
            with self.assertRaises(ValueError):
                observations.summarize(bad, sites)
        self.assertEqual(observations.summarize(rows[:1], sites[:1])["decisions"], {})

    def test_typed_replay_distinguishes_a_parse_error_from_a_second_abort(self):
        from option_evidence import only_change
        for path in cases.TOKEN:
            for action in ("commit", "abort"):
                plan = cases.after_finish(path, action)
                _, _, insert, finish, first, bad, second, again, last, _ = plan.steps
                self.assertTrue(only_change(bad.request, finish.request, path))
                self.assertEqual(finish.request["recoveryToken"], insert.expect.fields["recoveryToken"])
                self.assertTrue(same_pattern(finish.request, again.request))
                for read in (first, second, last):
                    self.assertTrue(same_pattern(read, child.read(plan.name, action == "commit")))
                mismatch = {"ok": 0, "code": 14, "errmsg": "type"}
                missing = {"ok": 0, "code": 251, "errmsg": "finished"}
                check(bad.expect, mismatch, {})
                with self.assertRaises(Violation):
                    check(bad.expect, missing, {})
                check(again.expect, {"ok": 1} if action == "commit" else missing, {})
                with self.assertRaises(Violation):
                    check(again.expect, mismatch, {})

    def test_reject_unrelated_member_or_missing_postcondition(self):
        plan = cases.history(cases.TOKEN[0], "commit")
        finish = plan.steps[5]
        stale = replace(finish, request={**finish.request, "recoveryToken": {"recoveryShardId": "other"}})
        steps = plan.steps[:5] + (stale,) + plan.steps[6:]
        rules = {key: {} for step in plan.steps for key in step.rules}
        for modified in (steps, plan.steps[:4] + plan.steps[5:]):
            with self.assertRaisesRegex(ValueError, "invalid child session"):
                contract.validate([replace(plan, steps=modified)], rules)
