"""Keep valid feeds, target ownership and analysis metrics after a malformed request."""

from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import release_inputs
from mongo80 import declared_queries as cases, external_pipes, shard_streams
from mongo80.terms import Binary, Number, Step, same_pattern


class QueryDeclarations(unittest.TestCase):
    def test_malformed_feeds_have_no_writer_and_reuse_the_paged_control(self):
        for plan, path in zip(cases.feeds(), cases.SOURCES, strict=True):
            bad, valid, more = plan.steps
            self.assertIs(type(bad), Step)
            value = "unknown" if path in cases.FORMATS else Binary(b"wrong")
            self.assertEqual(list(release_inputs.occurrences(bad.request, path)), [value])
            if path in cases.FORMATS:
                self.assertEqual(bad.expect.fields["code"], Number(2, True))
            self.assertEqual(bad.expect.fields["ok"], Number(0))
            self.assertTrue(same_pattern((valid, more), external_pipes.paged().steps))
            self.assertFalse(cases.independent(plan, 2))

    def test_change_to_the_registered_url_cannot_reach_a_reader(self):
        plan = next(cases.feeds())
        bad, feed, more = plan.steps
        body = deepcopy(feed.request)
        body[cases.EXTERNAL][0]["dataSources"][0]["url"] = "file://other.bson"
        mutated = replace(plan, steps=(bad, replace(feed, request=body), more))
        with self.assertRaisesRegex(ValueError, "invalid external"):
            contract.validate([mutated], {})

    def test_target_and_private_rows(self):
        plan = cases.targeted()
        bad, nested, control = [step for step in plan.steps if shard_streams.OPTION in step.request]
        self.assertEqual(nested.request, {**control.request, shard_streams.OPTION: {"shard": 42}})
        self.assertEqual(nested.expect.fields["code"], Number(14, True))
        self.assertEqual(bad.request, {**control.request, shard_streams.OPTION: Binary(b"wrong")})
        self.assertIn("target.watch", control.rules)
        self.assertEqual(sum("target.excluded" in s.rules for s in plan.steps), 2)
        self.assertFalse(cases.independent(plan, 8))
        self.assertEqual(plan.steps[-1].command, "find")

    def test_replay_flag_and_original_documents(self):
        seed, bad, valid, plain = cases.wrappers("find", "test").steps
        self.assertEqual(bad.request, {**valid.request, cases.REPLAY: Binary(b"wrong")})
        self.assertIs(valid.request[cases.REPLAY], False)
        self.assertEqual(bad.expect.fields["ok"], Number(0))
        rows = seed.request["documents"]
        self.assertEqual(valid.expect.fields["cursor"].fields["firstBatch"], rows[:1])
        self.assertEqual(plain.expect.fields["cursor"].fields["firstBatch"], rows)

    def test_analysis_error_is_empty_and_typed_command_reads_full_sample(self):
        for field in (cases.PREF, cases.DISTRIBUTION, "key"):
            seed, _, bad, valid, read = cases.analysis(field, "test").steps
            self.assertEqual(bad.request, {**valid.request, field: Binary(b"wrong")})
            self.assertTrue(set(cases.analysis_command.OUTPUT) <= set(bad.expect.absent))
            self.assertIn("keyCharacteristics", valid.expect.fields)
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], seed.request["documents"])
        clients = list(cases.histories(driver=True))
        self.assertEqual(len(clients), 5)
        self.assertTrue(all(cases.PREF not in s.request["command"] for p in clients for s in p.steps))
