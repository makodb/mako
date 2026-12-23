from dataclasses import replace
import unittest

import contract
import ledger
from mongo80 import syntax
from mongo80.terms import Binary, Kind, Long, Ref
import sources


class SyntaxAudit(unittest.TestCase):
    def test_distinct_ledgers_and_unavailable_templates(self):
        totals, commands = ledger.options(contract.compile_plans("all"))
        pages = {name: record["syntax"] for name, record in commands.items() if "syntax" in record}
        self.assertEqual(set(pages), {k for k, v in commands.items() if not v["fields"] and not v["removed"]})
        self.assertEqual({k for k, s in pages.items() if not s["inputs"]}, set(syntax.OTHER))
        inputs = [slot for item in pages.values() for slot in item["inputs"]]
        self.assertEqual(len(inputs), totals["syntaxInput"])
        self.assertEqual(len(inputs), sum(totals.get(key, 0) for key in
                                          ("syntaxWitnessed", "syntaxOpen", "syntaxUnresolved")))
        self.assertEqual(totals["syntaxReviewed"], len(syntax.ARGUMENTS))
        for slot in inputs:
            self.assertEqual(slot["occurrences"] > 0, slot["status"] == "witnessed")
        self.assertEqual(pages["abortTransaction"]["invocation"], "adminCommand")
        self.assertEqual(pages["endSessions"]["invocation"], "runCommand")
        self.assertEqual(pages["collMod"]["inputs"][0]["line"], 59)
        self.assertEqual(pages["replSetInitiate"]["inputs"][-1]["path"], "replSetInitiate.members[].host")

    def test_alternate_sources_remain_separate(self):
        from collections import Counter
        totals, commands = ledger.options(contract.compile_plans("all"))
        self.assertEqual((totals["alternatePages"], totals["alternatePaths"]), (3, 5))
        for name, (path, rule, specs) in syntax.ALTERNATE.items():
            page = commands[name]["syntax"]
            self.assertEqual(page["inputs"], [])
            for slot in page["alternate"]:
                self.assertGreaterEqual(slot["positiveRuleUses"], 1)
                self.assertEqual((slot["source"], slot["rule"]), (path, rule))
                self.assertEqual(slot["excluded"], int(name == "applyOps"))
            lines = [""] * max(v[0] for v in specs)
            for i, _, _, anchor in specs:
                lines[i - 1] += anchor
            self.assertEqual(len(list(sources.alternate_rows(name, {path: "\n".join(lines)}))), len(specs))
            with self.assertRaisesRegex(ValueError, "location"):
                list(sources.alternate_rows(name, {path: "\n" + "\n".join(lines)}))
            rows = next(r for r in sources.rows("syntax") if r["command"] == name)
            counts = Counter()
            empty = ledger.alternate_inputs(name, rows["alternate"], [], counts)
            self.assertEqual(counts["alternateOpen"], len(specs))
            self.assertFalse(any(slot["positiveRuleUses"] for slot in empty))

    def test_wrong_positive_arguments_do_not_pass(self):
        from collections import Counter
        slots = {r["command"]: r["alternate"] for r in sources.rows("syntax") if "alternate" in r}
        for name, key, invalid in (("applyOps", "applyOps", [1]), ("authenticate", "mechanism", "other"),
                                  ("whatsmyuri", "whatsmyuri", True)):
            step = next(s for p in contract.compile_plans("wire") for s in p.steps
                        if s.command == name and syntax.ALTERNATE[name][1] in s.rules)
            changed = replace(step, request={**step.request, key: invalid})
            with self.assertRaisesRegex(ValueError, "expected"):
                ledger.alternate_inputs(name, slots[name], [changed], Counter())

    def test_extractor_rejects_missing_or_moved_symbols(self):
        page = "db.runCommand({hello: 1})\n" + "\n"*76 + 'saslSupportedMechs: "db.username"\ncomment: <any>'
        template = sources.syntax_row("hello", page)
        self.assertEqual([i["line"] for i in template["inputs"]], [1, 78, 79])
        for altered in (page.replace("hello", "other"), page.replace("comment", "other"),
                        "\n" + page, page.replace("saslSupportedMechs", "_saslSupportedMechs")):
            with self.assertRaises(ValueError):
                sources.syntax_row("hello", altered)
        with self.assertRaisesRegex(ValueError, "new input template"):
            sources.syntax_row("applyOps", "db.runCommand({applyOps: 1})")

    def test_runtime_references_have_declared_kinds(self):
        for label, valid, invalid in [
            ("uuid", [Ref("session", Kind.UUID), Binary(bytes(16), 4)],
             [Ref("session"), Ref("session", Kind.STRING), Binary(bytes(15), 4), Binary(bytes(16), 0)]),
            ("string", [Ref("member"), Ref("host", Kind.STRING), "x"], [Ref("host"), Ref("x", Kind.UUID), 1]),
            ("long", [Long(1), Ref("n", Kind.INT64)], [1, True, Ref("n", Kind.UUID)]),
            ("document array", [[], [{}]], [{}, [1], [{}, None]]),
            ("literal false", [False], [0, True]),
            ("zero or one or document", [0, 1, {}], [False, 2, 1.0]),
            ("number or off", ["off", 1], ["on", True]),
        ]:
            for value in valid:
                self.assertIs(syntax.accepts(label, value), True, (label, value))
            for value in invalid:
                self.assertIs(syntax.accepts(label, value), False, (label, value))

    def test_session_and_transaction_inputs_are_checked_recursively(self):
        for name, change in [("endSessions", {"endSessions": [{"id": Binary(bytes(16), 0)}]}),
                             ("commitTransaction", {"autocommit": 0}),
                             ("replSetInitiate", {"replSetInitiate": {"members": [{"host": False}]}})]:
            plan, step = next((h, s) for h in contract.compile_plans() for s in h.steps if s.command == name)
            bad = replace(step, request={**step.request, **change})
            with self.assertRaisesRegex(ValueError, "syntax line"):
                ledger.options([replace(plan, steps=(bad,))])

    def test_parameter_metadata_is_never_a_witness(self):
        generic = {"setParameter": 1, "$db": "admin", "apiVersion": "1", "comment": "x"}
        self.assertFalse(syntax.values(generic, "<parameter>"))
        self.assertEqual(syntax.values({**generic, "logLevel": 2}, "<parameter>"), [2])
        clustered = {"setClusterParameter": {"defaultMaxTimeMS": {"readOperations": 100}}}
        self.assertEqual(syntax.values(clustered, "setClusterParameter.<parameter>"), [{"readOperations": 100}])
