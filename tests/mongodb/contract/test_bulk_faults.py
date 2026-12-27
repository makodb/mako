from dataclasses import replace
import unittest

import driver
from mongo80 import bulk_faults as b, server_faults
from mongo80.terms import Long, Violation, check


class BulkFaults(unittest.TestCase):
    def test_get_more_failure_stops_and_closes_that_cursor(self):
        for h in b.opening_errors():
            call, = [s for s in h.steps if s.command == "bulkWrite"]
            fields = call.expect.fields
            if h.index == 22:
                self.assertEqual(len(fields["events"]), 1)
                self.assertIn("result", call.expect.absent)
                self.assertEqual(call.request["repeatModel"], 100001)
                self.assertEqual(fields["events"][0]["command"].fields["ops"].count, 100000)
                continue
            self.assertEqual([e["name"] for e in fields["events"]], ["bulkWrite", "getMore", "killCursors"])
            env = {}
            cursor = fields["serverReplies"][0]["reply"].fields["cursor"].fields
            check(cursor["id"], Long(7), env)
            check(fields["events"][1]["command"].fields["getMore"], Long(7), env)
            with self.assertRaises(Violation):
                check(fields["events"][2]["command"].fields["cursors"], [Long(6)], env)
            self.assertEqual(fields["result"]["upsertedCount"], 2 if h.index == 9 else 3)
            self.assertEqual(fields["exception"].fields["code"], 8 if h.index == 9 else 2)

    def test_unordered_requires_the_returned_page_in_the_verbose_map(self):
        h = b.continuation(False, 23)
        call, = [s for s in h.steps if s.command == "bulkWrite"]
        fields = call.expect.fields
        cursor = fields["serverReplies"][0]["reply"].fields["cursor"].fields
        row, = cursor["firstBatch"]
        detail = fields["result"]["updateResults"]
        for i in range(3):
            self.assertEqual(row.choices[i].fields["idx"], i)
            self.assertEqual(list(detail.choices[i]), [str(i)])
            self.assertEqual(row.choices[i].fields["upserted"]["_id"], detail.choices[i][str(i)]["upsertedId"])
        self.assertEqual(row.agreement, detail.agreement)
        self.assertIsNotNone(row.agreement)

    def test_command_and_concern_errors_keep_distinct_prefixes(self):
        for concern, n in ((False, 100000), (True, 100001)):
            h = b.partial(concern)
            hello, install, call, disable, read = h.steps
            self.assertFalse(h.retry_writes)
            self.assertEqual(install.request["command"]["mode"], {"times": 2} if concern else {"skip": 1})
            fields = call.expect.fields
            self.assertFalse(fields["success"])
            self.assertEqual(fields["result"]["insertedCount"], n)
            self.assertEqual(read.expect.fields["reply"].fields["n"].value, n)
            self.assertEqual([r["reply"].fields["nInserted"] for r in fields["serverReplies"]],
                             [100000, 1] if concern else [100000])
            if concern:
                self.assertFalse(fields["exception"]["topLevelError"])
                self.assertEqual(set(fields["exception"]["writeConcernErrors"]), {"0", "1"})
            else:
                self.assertEqual(fields["exception"].fields["code"], 8)

    def test_one_activation_and_cleanup_and_no_unregistered_program(self):
        for plan in b.histories():
            start, stop = [s for s in plan.steps if server_faults.CONTROL in s.rules]
            mode = {18: {"skip": 1}, 20: {"skip": 1}, 21: {"times": 2}}.get(plan.index, {"times": 1})
            self.assertEqual(start.request["command"]["mode"], mode)
            self.assertEqual(stop.request["command"], server_faults.disable(start.request["command"]))
            with self.assertRaisesRegex(ValueError, "unreviewed server fault"):
                driver.connection_string(27017, replace(plan, steps=plan.steps[:-1]), None)
