from dataclasses import replace
import unittest

import contract
from mongo80 import session_methods as methods
from mongo80.terms import Bag, Binary, Bind, DifferentFrom, Kind, Ref, Violation, check


class MethodCleanup(unittest.TestCase):
    def test_each_pair_is_returned_to_the_client(self):
        plans = contract.compile_plans(methods.CLEANUP)
        self.assertEqual(len(plans), 47)
        self.assertEqual(len({p.name for p in plans}), len(plans))
        pairs = {methods.PAIR, *(mod.PAIR for mod in methods.families())}
        for plan in plans:
            ids = [s.expect.fields["events"][0]["command"].fields["lsid"]["id"]
                   for s in plan.steps if pairs.intersection(s.rules)]
            owner, other = ids
            self.assertIsInstance(owner, Ref)
            self.assertIsInstance(other, Bind)
            self.assertEqual(other.kind, DifferentFrom(Ref(owner.name, Kind.UUID4)))
            close = plan.steps[-1]
            self.assertEqual(close.request, {"api": "mongoc_client_destroy"})
            self.assertIn(methods.RETURNED, close.rules)
            event, = close.expect.fields["events"]
            self.assertEqual((event["name"], event["database"]), ("endSessions", "admin"))
            self.assertEqual(event["command"].fields["endSessions"],
                             Bag([{"id": Ref(owner.name)}, {"id": Ref(other.name)}]))
            self.assertFalse(methods.approved(replace(plan, steps=plan.steps[:-1])))

    def test_teardown_is_order_insensitive_but_checks_multiplicity(self):
        close = next(methods.histories()).steps[-1]
        command = close.expect.fields["events"][0]["command"]
        keys = [row["id"].name for row in command.fields["endSessions"].members]
        a, b = [Binary(bytes(6) + b"\x40\x01\x80" + bytes(6) + bytes([i]), 4) for i in (1, 2)]
        env = dict(zip(keys, (a, b), strict=True))
        left, right = {"id": a}, {"id": b}
        check(command, {"endSessions": [right, left]}, env)
        for items in ([], [left], [left, left], [right, left, right]):
            with self.assertRaises(Violation):
                check(command, {"endSessions": items}, env)
        with self.assertRaises(Violation):
            check(command, {"endSessions": [left, right], "lsid": left}, env)
