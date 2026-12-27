from copy import deepcopy
from dataclasses import replace
import unittest
from unittest.mock import patch

import bsoncodec
import contract
import driver
import message_codec
from message_sections import sections
from mongo80 import message_sections as model
from mongo80.predicate import equals, predicate
from mongo80.terms import RepeatedText, Violation, check
import wire


class PhysicalCommands(unittest.TestCase):
    def test_all_codecs_and_sequence_sizes(self):
        cases = model.transport_cases()
        self.assertEqual(len(cases), 8)
        self.assertCountEqual([p.name for p in cases],
                              [name for name in contract.compressor_cases("client") if name.startswith("driver-sections-")])
        for p in cases:
            trace = p.steps[-1].expect.fields["transport"]["requests"]
            self.assertEqual([r["name"] for r in trace],
                             ["insert", "update", "delete", "find", "bulkWrite", "find", "find"])
            self.assertEqual([{k: len(v) for k, v in row["sequences"].items()} for row in trace],
                             [{"documents": 4}, {"updates": 2}, {"deletes": 2}, {}, {"ops": 5, "nsInfo": 2}, {}, {}])
            self.assertEqual(len({r["codec"] for r in trace}), 1)
            self.assertEqual(trace[4]["body"].fields["$db"], "admin")
            self.assertEqual(trace[4]["body"].fields["writeConcern"], {"w": "majority"})
            self.assertEqual(trace[0]["body"].fields["$db"], "contract")
            self.assertIn("documents", trace[0]["body"].absent)

    def test_body_position_is_free_and_operation_order_matters(self):
        row = model.program(None, False).steps[-1].expect.fields["transport"]["requests"][4]
        doc = {**row["body"].fields, **row["sequences"]}
        raw = wire.frame(17, doc, ("nsInfo", "ops"))
        self.assertEqual(sections(raw)["name"], "bulkWrite")
        check(row, sections(raw), {})
        # Move both sequences before the body without changing the frame length.
        stop = 21 + len(bsoncodec.encode(row["body"].fields))
        check(row, sections(raw[:20] + raw[stop:] + raw[20:stop]), {})
        for codec in ("zlib", "snappy", "zstd"):
            compressed = message_codec.wrap(raw, codec)
            changed = {**row, "codec": model.codecs.IDS[codec]}
            check(changed, sections(compressed), {})
        wrong = deepcopy(doc)
        wrong["ops"].reverse()
        for value in (sections(wire.frame(18, doc, "ops")), sections(wire.frame(19, wrong, ("ops", "nsInfo"))),
                      sections(wire.frame(20, {"$db": "admin", **doc}, ("ops", "nsInfo")))):
            with self.assertRaises(Violation):
                check(row, value, {})

    def test_logical_array_is_insufficient(self):
        row = model.program("zlib", True).steps[-1].expect.fields["transport"]["requests"][0]
        command = {**row["body"].fields, **row["sequences"]}
        valid = wire.frame(12, command, "documents")
        actual = sections(message_codec.wrap(valid, "zlib"))
        check(row, actual, {})
        for changed in (sections(valid), sections(message_codec.wrap(wire.frame(12, command), "zlib")),
                        {**actual, "body": command}):
            with self.assertRaises(Violation):
                check(row, changed, {})

    def test_one_round_trip_per_write_group(self):
        for case in model.CASES:
            plan = model.sized(case)
            trace = plan.steps[-1].expect.fields["transport"]["requests"]
            self.assertEqual([e["name"] for e in trace], ["insert", "update", "delete", "find"])
            n = 1 if case == "one" else 2
            for event, name in zip(trace[:3], ("documents", "updates", "deletes"), strict=True):
                self.assertEqual(list(event["sequences"]), [name])
                self.assertEqual(len(event["sequences"][name]), n)
                self.assertIn(name, event["body"].absent)
            result = plan.steps[-4].expect.fields["reply"].fields
            self.assertEqual([result[k] for k in ("nInserted", "nMatched", "nModified", "nRemoved")], [n] * 4)
            new = [x["u"] for x in trace[1]["sequences"]["updates"]]
            self.assertEqual(new, [x["q"] for x in trace[2]["sequences"]["deletes"]])
            old = trace[0]["sequences"]["documents"]
            self.assertNotEqual(old, new)
            self.assertEqual(len(bsoncodec.encode(old[-1])), model.LIMIT if case == "large" else 23)
            self.assertEqual(len(bsoncodec.encode(new[-1])), model.LIMIT if case == "large" else 23)
            # Extra application messages cannot silently satisfy a prediction for one round trip.
            with self.assertRaises(Violation):
                check(trace, [*trace, trace[2]], {})

    def test_symbolic_equality_does_not_accept_the_old_large_value(self):
        value = RepeatedText("y", 4)
        self.assertTrue(equals("yyyy", value) and equals(value, "yyyy"))
        matches = predicate({"a": value}, set())
        for good in ("yyyy", value):
            self.assertTrue(matches({"a": good}))
        for bad in ("yyy", "yyyx", "yyyyy", 4, RepeatedText("x", 4), RepeatedText("y", 3)):
            self.assertFalse(matches({"a": bad}))

    def test_edited_observer_plan_is_excluded(self):
        p = model.program("zstd", True)
        with patch("client_frames.observe") as relay, self.assertRaises(ValueError):
            driver.observe(None, 1, replace(p, steps=p.steps[1:]))
        relay.assert_not_called()
