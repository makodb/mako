from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
import review_ledger
import run
from mongo80 import retry_sequences as model, server_faults
from mongo80.terms import Violation, check


class RetrySequences(unittest.TestCase):
    def test_original_concern_and_release_test_have_distinct_inputs(self):
        literal, release, *_ = model.histories()
        left = literal.steps[1].request["command"]["data"]["writeConcernError"]
        right = release.steps[1].request["command"]["data"]["writeConcernError"]
        self.assertEqual(left, {"code": 91})
        self.assertEqual(right, {**left, "errmsg": "Triggered by failpoint"})
        primary = literal.steps[2].expect.fields["error"]
        alternate = literal.steps[2].review.expect.fields["error"]
        for want, other, error in ((primary, alternate, {"writeConcern": True, "code": 91}),
                                   (alternate, primary, {"writeConcern": False, "code": 0,
                                                         "message": "", "domain": "other"})):
            check(want, error, {})
            with self.assertRaises(Violation):
                check(other, error, {})
        self.assertIsNone(getattr(release.steps[2], "review", None))

    def test_command_helper_arms_the_second_failure_without_consuming_it(self):
        _, _, modify, general, bulk, *_ = model.histories()
        for p, name, count in ((modify, "findAndModify", 2), (general, "insert", 1), (bulk, "bulkWrite", 2)):
            step = p.steps[2]
            self.assertEqual(step.command, name)
            self.assertEqual(step.request["afterAttempt"]["command"]["data"]["failCommands"], [name])
            events = step.expect.fields["events"]
            self.assertEqual(len(events), count)
            for e in events:
                self.assertEqual("txnNumber" in e["command"].absent, count == 1)
            self.assertEqual(p.steps[3].expect.fields["reply"].fields["count"].delta, count)

    def test_original_bulk_reply_is_required_in_both_projections(self):
        p = model.concern_api(model.BULK, "bulk", 4)
        step = p.steps[2]
        self.assertEqual(step.review.rule, model.UNPARSED)
        left, right = step.expect.fields["exception"].fields, step.review.expect.fields["exception"].fields
        self.assertEqual(left["errorReply"], right["errorReply"])
        self.assertFalse(left["topLevelError"] or right["topLevelError"])
        self.assertIn("result", step.expect.fields)
        self.assertIn("result", step.review.expect.absent)
        self.assertEqual(left["writeConcernErrors"]["0"]["code"], 91)
        self.assertEqual(right["writeConcernErrors"], {})

    def test_error_selection_depends_on_each_attempt(self):
        first, last = (91, ()), (10107, ())
        none = (91, (model.NO_WRITE,))
        later = (10107, (model.NO_WRITE,))
        for seq, chosen in (((first, last, none), last), ((first, later, later), first),
                            ((none, later, later), none), ((none, last, later), last)):
            self.assertEqual(model.selected_error(seq), chosen)

    def test_cleanup_and_readback_are_independent_only_for_the_registered_application_step(self):
        plans = list(model.histories())
        self.assertEqual(plans, contract.compile_plans("retry-sequences"))
        for p in plans:
            self.assertEqual(run.selected("retry-sequences", p.name), [server_faults.bootstrap(), p])
            self.assertEqual([run.independent_tail(p, n) for n in range(1, 6)],
                             [False, False, True, False, False])
            self.assertEqual(p.steps[3].request["command"], server_faults.OFF)
            self.assertEqual(p.steps[4].command, "find")
            uri = driver.connection_string(28907, p, None)
            self.assertIn("retryReads=true" if p.retry_reads else "retryWrites=true", uri)
            changed = deepcopy(p)
            changed.steps[2].request["afterAttempt"]["command"]["mode"] = "off"
            self.assertFalse(run.independent_tail(changed, 3))
            with self.assertRaisesRegex(ValueError, "unreviewed server fault"):
                driver.connection_string(28907, changed, None)
            self.assertFalse(run.independent_tail(replace(p, steps=p.steps[:-1]), 3))

    def test_both_predictions_must_share_the_same_private_profile(self):
        rules = contract.rulebook()
        self.assertEqual(rules[model.UNSET]["publishedAgainst"], model.ORIGINAL)
        for key in (model.UNSET, model.ORIGINAL):
            rule = dict(rules[key], witness="router-faults")
            with self.assertRaisesRegex(ValueError, "unbound published comparison"):
                review_ledger.audit({**rules, key: rule})
