import unittest

import contract
from mongo80 import command_logs as log, log_limits as model, log_output
from mongo80.terms import AsciiLog, LogPrefix, Ref, Unsupported, Violation, check


class LogLimits(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.programs = [p for p in model.histories() if not isinstance(p, log_output.Program)]

    def test_setup_and_event_scope(self):
        self.assertEqual(contract.compile_plans(model.SUITE), [*self.programs, *log_output.histories()])
        setter = log.OPTIONS + "set_max_document_length"
        default, five, unicode, failure = self.programs
        self.assertFalse(any(s.request["api"] == setter for s in default.steps))
        ins, find = [s for s in default.steps if s.request.get("observeLogs")]
        self.assertEqual(ins.request["documents"], [{"x": "y"}] * 100)
        self.assertEqual(len(find.expect.fields["rows"].members), 100)
        for p, sizes in ((five, [5]), (unicode, [log.LENGTH, *range(201)]),
                         (failure, list(range(len(model.PREFIX) + 1)))):
            self.assertEqual([s.request["length"] for s in p.steps if s.request["api"] == setter], sizes)
            self.assertEqual(sum(bool(s.request.get("observeLogs")) for s in p.steps), len(sizes) + (p is five))
        for p in self.programs:
            self.assertEqual(p.steps[-1].request, {"api": log.SET, "clear": True})

    def test_byte_budgets(self):
        table = ("...", "x...", "x...", "x©...", "x©...", "x©...",
                 "x©\ufffd...", "x©\ufffd...", "x©\ufffd...", "x©\ufffd...",
                 "x" + model.TEXT + "...", "x" + model.TEXT + "y")
        for i, expected in enumerate(table):
            env = {"original": table[-1]}
            term = LogPrefix(Ref("original"), i)
            check(term, expected, env)
            with self.assertRaises(Violation):
                check(term, expected + ".", env)
        check(LogPrefix(Ref("text"), 40), "short", {"text": "short"})
        with self.assertRaises(Unsupported):
            LogPrefix(Ref("text"), -1)
        with self.assertRaises(Violation):
            check(LogPrefix(Ref("text"), 4), "...", {"text": {}})

    def test_ascii_length_prefix_and_suffix(self):
        term = AsciiLog(5, True, '{ "')
        check(term, '{ "ok...', {})
        for bad in ('{ "ok..', '{ "ok....', '{ "okxxx', 'xx"ok...', '{ "©x...', {}):
            with self.assertRaises(Violation):
                check(term, bad, {})
        full = AsciiLog(5, False)
        check(full, "{}", {})
        for bad in ("", "123...", "123456", "..."):
            with self.assertRaises(Violation):
                check(full, bad, {})

    def test_published_utf8_positions(self):
        steps = [s for s in self.programs[-1].steps if s.request.get("observeLogs")]
        logged = [s.expect.fields["logs"][0]["calls"][log.DATA].fields["command"] for s in steps]
        sizes = [len(s.encode("utf-8")) - 3 for s in logged]
        self.assertEqual(len(steps), 113)
        self.assertEqual(sorted(set(range(len(steps))) - set(sizes)), [46, 70, 71, 94, 95, 96])
        for index, text in enumerate(logged):
            self.assertEqual(text, model.PREFIX[:index].decode("utf-8", "ignore") + "...")

    def test_unknown_controls_preserve_failure_and_do_not_count_as_commands(self):
        steps = [s for p in self.programs for s in p.steps if model.control(s, s.command)]
        self.assertEqual(len(steps), 114)
        self.assertFalse(model.control(steps[0], "find"))
        self.assertEqual(steps[0].request["command"], {"notARealCommand": True})
        fields = steps[0].expect.fields
        failure = fields["logs"][1]["calls"][log.DATA].fields["failure"]
        reply = {"ok": 0, "code": 59, "codeName": "CommandNotFound", "errmsg": "unrecognized"}
        bindings = {}
        check(fields["reply"], reply, bindings)
        check(failure, reply, bindings)
        for bad in ("unrec...", {**reply, "errmsg": "unrec..."}, {"code": 59}):
            with self.assertRaises(Violation):
                check(failure, bad, bindings)
