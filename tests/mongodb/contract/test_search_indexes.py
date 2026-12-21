import unittest

import contract
import sources
from mongo80 import search_indexes as search
from mongo80.terms import Violation, check


def from_example(example):
    op = example["operation"]
    args = example["arguments"]
    if op in ("createSearchIndex", "createSearchIndexes"):
        indexes = [args["model"]] if op == "createSearchIndex" else args["models"]
        return {"createSearchIndexes": "collection0", "indexes": indexes}
    if op in ("dropSearchIndex", "updateSearchIndex"):
        return {op: "collection0", **args}
    if op != "listSearchIndexes":
        raise ValueError(op)
    spec = {"name": args["name"]} if "name" in args else {}
    return {"aggregate": "collection0", "pipeline": [{"$listSearchIndexes": spec}],
            "cursor": args.get("aggregationOptions", {})}


class SearchIndexTests(unittest.TestCase):
    def test_every_upstream_operation_and_started_command_has_a_witness(self):
        examples = sources.rows("search_indexes")
        self.assertEqual(len(examples), 13)
        self.assertEqual(len({(item["file"], item["position"]) for item in examples}), 13)
        requests = list(search.requests("collection0"))
        used, explicit = set(), set()
        for item in examples:
            cmd = from_example(item)
            index = requests.index(cmd)
            used.add(index)
            event = dict(item["event"])
            self.assertEqual(event.pop("$db", "database0"), "database0")
            if "aggregate" in event:
                event.setdefault("cursor", {})
            self.assertEqual(event, cmd)
            self.assertIs(item["error"]["isError"], True)
            if "errorContains" in item["error"]:
                self.assertEqual(item["error"]["errorContains"], "Atlas")
                explicit.add(index)
        self.assertEqual(used, set(range(len(requests))))
        self.assertEqual(used, explicit)

    def test_both_paths_require_replica_and_embed_each_request(self):
        raw = list(search.histories())
        calls = list(search.clients())
        self.assertEqual(len(raw), 20)
        self.assertEqual(len(calls), 20)
        plans = contract.compile_plans("search-indexes")
        self.assertEqual(len(plans), 40)
        for plan in plans:
            self.assertEqual(plan.profile, "replica")
            self.assertIn(plan, contract.compile_plans("replica"))
        for i, (wire, client) in enumerate(zip(raw, calls, strict=True)):
            step = wire.steps[1]
            self.assertEqual([s.command for s in wire.steps[2:]], ["listIndexes", "find"])
            self.assertEqual({k: v for k, v in step.request.items() if k != "$db"},
                             list(search.cases("places"))[i][0])
            operation = client.steps[1]
            expected = list(search.cases(operation.request["collection"]))[i][0]
            self.assertEqual(step.command, operation.command)
            check(operation.expect.fields["events"][0]["command"], expected, {})
            self.assertFalse(operation.expect.fields["success"])

    def test_selectors_are_exclusive_and_wire_events_preserve_omissions(self):
        for selector in ({"id": "a"}, {"name": "b"}):
            self.assertTrue(search.valid_selector(selector))
        for invalid in ({}, {"id": 1}, {"name": False}, {"id": "a", "name": "b"}):
            self.assertFalse(search.valid_selector(invalid))
        for plan in search.clients():
            call = plan.steps[1]
            if "client.search_selector" in call.rules:
                pattern = call.expect.fields["events"][0]["command"]
                for key in ("id", "name"):
                    with self.assertRaises(Violation):
                        check(pattern, {**call.request["command"], key: "unexpected"}, {})

    def test_ledger_checks_nested_models_but_keeps_table_cell(self):
        fields = contract.coverage(command="createSearchIndexes")["createSearchIndexes"]["fields"]
        paths = {f["path"]: f for f in fields}
        for key, count in (("name", 6), ("type", 3), ("definition", 7)):
            record = paths["indexes[]." + key]
            self.assertEqual(record["occurrences"], count)
            self.assertEqual(record["sourceCell"], "indexes." + key)
            self.assertTrue(record["evidence"])

    def test_standard_definition_form_and_shared_row_types(self):
        for mapping in ({}, {"dynamic": False}, {"fields": {}}, {"dynamic": 0}):
            with self.assertRaises(ValueError):
                search.standard(mapping)
        for bad in ({"storedSource": 1}, {"synonyms": "terms"}, {"analyzers": {}}):
            with self.assertRaises(ValueError):
                search.standard({"dynamic": True}, **bad)
        for command in ("createSearchIndexes", "updateSearchIndex"):
            shared = [f for f in contract.coverage(command=command)[command]["fields"] if "source" in f]
            self.assertEqual(len(shared), 8)
            self.assertTrue(all(f["status"] == "witnessed" for f in shared))
            [stored] = [f for f in shared if f["sourceCell"] == "storedSource"]
            self.assertEqual(stored["effectiveType"], "boolean or document")

    def test_generic_failure_or_cursor_never_counts_as_atlas_rejection(self):
        check(search.ERROR, {"ok": 0, "errmsg": "Requires Atlas"}, {})
        for reply in ({"ok": 1}, {"ok": 0, "errmsg": "unknown command"},
                      {"ok": 0, "errmsg": "Atlas", "cursor": {}}):
            with self.assertRaises(Violation):
                check(search.ERROR, reply, {})
        for domain, message in (("other", "Atlas"), ("server", "wrong syntax")):
            with self.assertRaises(Violation):
                check(search.CLIENT_ERROR, {"domain": domain, "message": message, "code": 2}, {})


class HostedStageTests(unittest.TestCase):
    def test_self_managed_stages_are_rejection_only(self):
        plans = contract.compile_plans("search-stages")
        self.assertEqual(len(plans), 10)
        self.assertEqual({h.profile for h in plans}, {"replica"})
        stages = list(search.hosted_stages())
        self.assertEqual([next(iter(stage)) for stage in stages], ["$search", "$searchMeta", "$vectorSearch"])
        for plan in plans:
            self.assertEqual([s.command for s in plan.steps], ["insert", "aggregate", "find"])
            step = plan.steps[1]
            if plan.name.startswith("driver-"):
                request = step.request
                self.assertIn(request["pipeline"][0], stages)
                self.assertIs(step.expect.fields["success"], False)
                self.assertEqual(step.expect.fields["rows"], [])
                self.assertEqual(step.expect.fields["error"].fields["domain"], "server")
            else:
                check(step.expect, {"ok": 0, "code": 1, "errmsg": "unavailable"}, {})
                for bad in ({"ok": 1}, {"ok": 0, "code": 1, "errmsg": "unavailable", "cursor": {}},
                            {"ok": 0, "code": True, "errmsg": "error"}, {"ok": 0, "code": 1, "errmsg": ""}):
                    with self.assertRaises(Violation):
                        check(step.expect, bad, {})

    def test_placement_restrictions_are_separate_from_stage_availability(self):
        items = list(search.pipelines())
        stages = list(search.hosted_stages())
        self.assertEqual([pipe[0]["$facet"]["results"][0] for rule, pipe in items if rule == "search.facet"], stages)
        self.assertEqual([pipe[0]["$lookup"]["pipeline"][0] for rule, pipe in items
                          if rule == "search.vector_lookup"], [stages[2]])
