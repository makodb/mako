from dataclasses import replace
import unittest

import bsoncodec
import driver
import driver_model
import grid_indices
import peer_calls
import wire
from mongo80 import grid_removal as grid
from mongo80.terms import Contains, Violation, check, same_pattern


class GridIndices(unittest.TestCase):
    def setUp(self):
        self.public, self.script = grid.Case(3).compile()
        self.observation, replies = grid.DIAGNOSTIC.compile()
        self.assertTrue(same_pattern(replies, self.script))
        self.normal = self.public.steps[1].expect.fields["events"][1:]
        self.diagnostic = self.observation.steps[1].expect.fields["events"][1:]

    def test_identical_driver_inputs_and_private_replies(self):
        for public, diagnostic in zip(self.public.steps, self.observation.steps, strict=True):
            self.assertTrue(same_pattern(public.request, diagnostic.request))
            self.assertTrue(set(public.rules).isdisjoint(diagnostic.rules))
        grid_indices.registered(self.observation, self.script)
        self.assertIsNone(peer_calls.selected(grid.DIAGNOSTIC, self.observation, self.script))
        self.assertIsNotNone(peer_calls.selected(grid.PUBLIC[-1], self.public, self.script))
        for wrong in (self.public, replace(self.observation, steps=self.public.steps)):
            with self.assertRaises(ValueError):
                grid_indices.registered(wrong)
        with self.assertRaises(ValueError):
            grid_indices.registered(self.observation, self.script[:-1])
        with self.assertRaises(ValueError):
            driver.invoke(None, 0, self.observation, removal_peer=object())

    @staticmethod
    def repeated(data):
        # An in-memory parser fixture. No call to the network.
        return data.replace(b"\x071\0", b"\x070\0").replace(b"\x072\0", b"\x070\0")

    def test_sequence_keys_are_never_normalized(self):
        for ordinary, alternate in zip(self.normal, self.diagnostic, strict=True):
            body = {**ordinary["command"].fields, "$db": "contract"}
            valid = wire.frame(1, body, "deletes")
            repeated = self.repeated(valid)

            def verify(frame, event, special):
                driver_model.verify_sequences(frame, event, grid.DIAGNOSTIC.hello(), {}, "delete", {"deletes"},
                                              inspect_indices=special)

            verify(valid, ordinary, False)
            verify(repeated, alternate, True)
            for frame, event, mode in ((repeated, ordinary, False), (valid, alternate, True),
                                       (repeated, ordinary, True), (repeated, alternate, False),
                                       (valid.replace(b"\x071\0", b"\x070\0"), alternate, True)):
                with self.assertRaises(Violation):
                    verify(frame, event, mode)
            pos = repeated.index(b"\x070\0") + 3
            wrong_id = repeated[:pos] + b"\x11" + repeated[pos + 1:]
            with self.assertRaises(Violation):
                verify(wrong_id, alternate, True)

    def test_two_checked_command_events_only_on_the_wrapper_call(self):
        def document(item):
            if type(item) is Contains:
                return document(item.fields)
            if type(item) is list:
                return [document(value) for value in item]
            if type(item) is dict:
                return {key: document(value) for key, value in item.items()}
            return item

        docs = []
        for step in self.public.steps:
            events = document(step.expect.fields["events"])
            docs.append(bsoncodec.encode({"success": True, "events": events}))
        ordinary = b"".join(docs)
        recorded = self.repeated(ordinary)
        driver.decode_results(ordinary, 3)
        with self.assertRaises(driver.MalformedReply):
            driver.decode_results(recorded, 3)
        replies = grid_indices.results(self.observation, recorded)
        for step, value in zip(self.observation.steps, replies, strict=True):
            check(step.expect, value, {})
        with self.assertRaises(Violation):
            check(self.public.steps[1].expect, replies[1], {})
        for data in (ordinary, recorded + docs[-1], self.repeated(docs[1]) + docs[0] + docs[-1]):
            with self.assertRaises(Violation):
                grid_indices.results(self.observation, data)
        with self.assertRaises(ValueError):
            grid_indices.results(self.public, recorded)
