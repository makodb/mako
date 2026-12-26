import unittest

from mongo80 import trace_cursors as cursors
from mongo80.terms import Violation, check
from test_trace_prose import span


class CursorTraces(unittest.TestCase):
    def setUp(self):
        self.host = dict(span("a"), name="caller-scope")
        self.op = span("b", self.host, **{"db.operation.name": "find"})
        self.find = span("c", self.op, **{"db.command.name": "find"})
        self.ops = [dict(span(k, self.host, **{"db.operation.name": "getMore"}), name="getMore traces.items")
                    for k in "de"]
        self.cmds = [span(k, op, **{"db.command.name": "getMore"}) for k, op in zip("12", self.ops)]
        for row in [self.op, self.find, *self.ops, *self.cmds]:
            row["db.mongodb.cursor_id"] = "-13"
            row["cursorInt64"] = True
        self.sample = {"commands": ["find", "getMore", "getMore"], "count": 5, "result": "ok", "created": "-13",
                       "requested": ["-13", "-13"], "returned": ["-13", "0"],
                       "finished": [[1, 0], [1, 1], [1, 2]],
                       "spans": [self.find, self.op, *self.cmds, *self.ops, self.host]}

    def verify(self, name):
        actual = cursors.measure(name, self.sample)
        if name == "error":
            actual["faults"] = 1
        check(cursors.history(name).steps[0].expect, actual, {})

    def test_distinct_operations_and_continuation_types(self):
        for key in set(cursors.TRIALS) - {"gather", "error", "close"}:
            self.verify(key)
        self.cmds[1]["cursorInt64"] = False
        self.verify("sent")
        with self.assertRaises(Violation):
            self.verify("sent_type")
        self.cmds[1]["db.mongodb.cursor_id"] = "0"
        with self.assertRaises(Violation):
            self.verify("sent")
        self.cmds[1]["parent"] = self.ops[0]["id"]
        with self.assertRaises(Violation):
            self.verify("driven")

    def test_no_extra_operation_on_internal_drain(self):
        self.sample["spans"] = [self.find, *self.cmds, self.op, self.host]
        for cmd in self.cmds:
            cmd["parent"] = self.op["id"]
        self.verify("gather")
        self.sample["spans"].append(self.ops[0])
        with self.assertRaises(Violation):
            self.verify("gather")

    def test_early_close_omits_single_id_attribute_even_with_one_target(self):
        kill = span("f", self.host, **{"db.command.name": "killCursors"})
        self.sample.update(commands=["find", "killCursors"], count=1, closed=["-13"],
                           spans=[self.find, self.op, kill, self.host])
        self.verify("close")
        kill["db.mongodb.cursor_id"] = "-13"
        with self.assertRaises(Violation):
            self.verify("close")

    def test_failed_getmore_must_finish_before_cleanup(self):
        self.ops[0]["error.type"] = "ReadException"
        self.sample.update(commands=["find", "getMore", "killCursors"], count=2, code=2,
                           result="ReadException", beforeClose=1, requested=["-13"], returned=[],
                           spans=[self.find, self.op, self.cmds[0], self.ops[0], self.host])
        self.verify("error")
        self.sample["beforeClose"] = 0
        with self.assertRaises(Violation):
            self.verify("error")
