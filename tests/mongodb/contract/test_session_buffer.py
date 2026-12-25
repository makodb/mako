import unittest

import contract
from mongo80 import session_buffer as model
from mongo80.terms import Bind, DifferentFrom, Long


class BufferedSessions(unittest.TestCase):
    def test_identities_and_position(self):
        plans = list(model.histories())
        self.assertEqual(plans, contract.compile_plans(model.SUITE))
        for paged, plan in enumerate(plans):
            events, borrowed, rows = [], [], []
            for step in plan.steps:
                fields = step.expect.fields
                if step.request["api"] == "mongoc_cursor_get_id":
                    cursor_id = fields["id"]
                if step.command in ("find", "getMore"):
                    event, = fields["events"]
                    events.append(event["command"].fields["lsid"]["id"])
                if step.request["api"] == "mongoc_client_session_get_lsid":
                    borrowed.append((len(rows), cursor_id, fields["lsid"]["id"]))
                if step.request["api"] == "mongoc_cursor_next" and fields["advanced"]:
                    rows.append(fields["row"]["_id"])
            self.assertEqual(rows, list(range(5 if paged else 2)))
            self.assertEqual(events, [Bind(model.LSID.name, model.LSID.kind)] + [model.LSID] * paged)
            self.assertEqual(borrowed[-1], (len(rows)-1, Long(0), model.LSID))
            self.assertEqual(len(borrowed), 1 + paged)
            if paged:
                n, live, other = borrowed[0]
                self.assertEqual(n, 1)
                self.assertIsInstance(live, Bind)
                self.assertEqual(other, DifferentFrom(model.LSID))
            self.assertEqual(plan.steps[-1].request["api"], "mongoc_cursor_destroy")
