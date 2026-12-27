"""The argument ledger follows the on-wire spelling and the IDL namespace mode."""

from collections import Counter
from dataclasses import replace
import unittest

from mongo80 import command_aliases, member_discovery, syntax
from mongo80.terms import Binary, Kind, Long, Ref, Step, fail, ok
import command_arguments as args
import contract
import release_inputs
import sources


class CommandArguments(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        rows = sources.rows("declarations")
        cls.records = {d["command"]: d for d in rows if "command" in d}
        cls.types = {d["symbol"]: d for d in rows if "command" not in d}

    def test_first_element_source_has_stable_spelling_value_and_location(self):
        for name, (line, _, marker) in syntax.FIRST.items():
            page = f"manual/reference/command/{name}.txt"
            prefix = "\n" * (line - 1)
            cell = f"{name}: {marker},"
            self.assertEqual(sources.first_argument(name, {page: prefix + cell})["firstArgument"]["line"], line)
            for altered in (cell + "0", "\n" + cell, "other" + cell, f"{name}: true"):
                with self.subTest(name=name, cell=altered), self.assertRaisesRegex(ValueError, "first argument"):
                    sources.first_argument(name, {page: prefix + altered})
        for name, (source, position, _, anchors) in syntax.FIRST_RELEASE.items():
            lines = [anchors.get(n, "") for n in range(1, max(anchors) + 1)]
            self.assertEqual(sources.first_argument(name, {source: "\n".join(lines)})["firstArgument"]["line"], position)
            for n in anchors:
                changed = lines.copy()
                changed[n - 1] += "x"
                with self.assertRaisesRegex(ValueError, "first argument"):
                    sources.first_argument(name, {source: "\n".join(changed)})

    def test_missing_and_conflicting_sources_are_rejected(self):
        page = {"removed": None, "fields": []}
        with self.assertRaisesRegex(ValueError, "missing"):
            args.identify("ping", page)
        self.assertIsNone(args.identify("removed", {**page, "removed": "5.0"}))
        item = {"line": 2, "path": "ping", "form": "integer one"}
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            args.identify("ping", {**page, "syntax": {"inputs": [item]}, "firstArgument": item})

    def test_namespace_modes_and_release_specific_forms(self):
        def form(name, v, scope=None, key=None):
            return args.release_shape(self.records[name], key or name, v, self.types, scope or {})

        self.assertEqual(form("getMore", Ref("id")), "unresolved")
        self.assertEqual(form("getMore", Ref("id"), {"id": Kind.LIVE_CURSOR}), "checked")
        self.assertEqual(form("getMore", 3), "outside")
        self.assertEqual(form("find", Binary(bytes(16), 4)), "checked")
        self.assertEqual(form("find", Binary(bytes(16), 0)), "outside")
        self.assertEqual(form("insert", Binary(bytes(16), 4)), "outside")
        self.assertEqual(form("aggregate", 1), "collectionless")
        self.assertEqual(form("checkMetadataConsistency", Long(1)), "collectionless")
        self.assertEqual(form("aggregate", True), "outside")
        self.assertEqual(form("find", 1), "outside")
        self.assertEqual(form("getParameter", "*"), "noDeclaration")
        self.assertEqual(form("getParameter", {}), "checked")
        self.assertEqual(form("shardCollection", "a.b", key="shardcollection"), "checked")
        self.assertEqual(form("setQuerySettings", Ref("hash", Kind.HEX)), "checked")
        self.assertEqual(form("applyOps", [None]), "outside")

    def test_aliases_are_requests_in_their_own_right(self):
        for name, step in (("hello", member_discovery.Greeting((), {"ismaster": 1}, ok())),
                           ("movePrimary", command_aliases.Alias((), {"moveprimary": "db"}, ok()))):
            key = next(iter(step.request))
            self.assertEqual(args.spelling(name, step), key)
            for bad in (replace(step, request={"other": 1, **step.request}), Step((), step.request, ok())):
                with self.assertRaisesRegex(ValueError, "first key"):
                    args.spelling(name, bad)

    def test_wrong_argument_with_ignored_or_missing_declaration(self):
        for name, value in (("getShardMap", True), ("listDatabases", 0), ("bulkWrite", None)):
            entry = next(row for row in sources.rows("commands") if row["command"] == name)
            site = {"step": 1, "history": "test"}
            step = Step((), {name: value}, fail(2))
            audit = release_inputs.RequestAudit(self.types, contract.handles)
            audit.bind({}, step, site)
            with self.assertRaisesRegex(ValueError, "argument"):
                args.inspect(self.records[name], {**entry, "fields": []}, [(step, site)], audit, Counter())
