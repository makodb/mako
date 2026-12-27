from copy import deepcopy
from dataclasses import replace
import unittest

import contract
from mongo80.catalog import Catalog
from mongo80 import replica, routing
from mongo80.metadata import SPARSE, TEXT, check_metadata, inventory
from mongo80.terms import Long, Unsupported, Violation, check
import run


class MetadataTests(unittest.TestCase):
    def setUp(self):
        self.catalogs = {}
        for db, coll in (("a", "sales"), ("b", "sales"), ("b", "stock")):
            c = Catalog(exists=True)
            c.create_indexes([TEXT], {}, set())
            self.catalogs[db, coll] = c
        self.catalogs["a", "stock"] = Catalog(exists=True)

    def test_filters_are_intersected_and_validation_is_nonmutating(self):
        before = deepcopy(self.catalogs)
        cases = [(None, None, ("b.stock", "a.sales", "b.sales")), ("a", None, ("a.sales",)),
                 (None, "sales", ("a.sales", "b.sales")), ("b", "sales", ("b.sales",)), ("a", "stock", ())]
        for db, coll, expected in cases:
            step = check_metadata(self.catalogs, db, coll)
            errors = [{"ns": ns, "code": 323, "codeName": "APIStrictError",
                       "errmsg": "strict index"} for ns in expected]
            result = {"ok": 1, "hasMoreErrors": False, "apiVersionErrors": errors}
            check(step.expect, result, {})
            for change in ({"ok": 0}, {"hasMoreErrors": True}, {"apiVersionErrors": [*errors, {}]}):
                with self.assertRaises(Violation):
                    check(step.expect, {**result, **change}, {})
        self.assertEqual(before, self.catalogs)
        check(check_metadata(self.catalogs, strict=False).expect, {"ok": 1, "apiVersionErrors": []}, {})

    def test_each_strict_finding_requires_identity_namespace_and_description(self):
        step = check_metadata(self.catalogs, "b", "stock", deprecation=False)
        error = {"ns": "b.stock", "code": 323, "codeName": "APIStrictError", "errmsg": "failure"}
        for change in ({"ns": "b.sales"}, {"code": 72}, {"codeName": "Other"}, {"errmsg": ""}):
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "apiVersionErrors": [{**error, **change}]}, {})
        with self.assertRaises(Unsupported):
            check_metadata(self.catalogs, strict=1)
        sales = self.catalogs["a", "sales"]
        before = deepcopy(sales.indexes)
        result = sales.create_indexes([{"key": {"other": "text"}, "name": "another"}], {}, set())
        check(result, {"ok": 0}, {})
        self.assertEqual(sales.indexes, before)
        self.catalogs["a", "stock"].create_indexes([SPARSE], {}, set())
        probe = check_metadata(self.catalogs, "a", "stock")
        check(probe.expect, {"ok": 1, "apiVersionErrors": [dict(error, ns="a.stock")]}, {})
        with self.assertRaises(Violation):
            check(probe.expect, {"ok": 1, "apiVersionErrors": []}, {})
        self.catalogs["a", "stock"].indexes["other"] = {"key": {"x": 1}, "name": "other", "hidden": True}
        with self.assertRaises(Unsupported):
            check_metadata(self.catalogs)

    def test_global_scan_uses_a_private_catalog_and_a_repeated_check(self):
        all_groups = list(run.deployments(contract.compile_plans("all")))
        for profile, group in all_groups:
            if any(s.command == "validateDBMetadata" for h in group for s in h.steps):
                if profile == replica.ROUTER:
                    self.assertEqual(group[:-1], [routing.bootstrap()])
                    self.assertEqual(group[-1].name, "metadata_router")
                else:
                    self.assertEqual(len(group), 1)
        plan = inventory()
        steps = [s for s in plan.steps if s.command == "validateDBMetadata"]
        self.assertEqual(steps[1].expect, steps[-3].expect)
        self.assertEqual(len(steps[-2].expect.fields["apiVersionErrors"].members), 0)
        self.assertEqual(len(steps[-1].expect.fields["apiVersionErrors"].members), 2)

    def test_consistency_survives_a_separate_disputed_prohibition(self):
        plan = run.selected("metadata", "metadata_sparse")[0]
        _, create, listing = plan.steps
        primary = {"name": "_id_", "key": {"_id": 1}}
        before = {"ok": 1, "cursor": {"id": Long(0), "ns": "catalog_meta_sparse.items",
                                       "firstBatch": [primary]}}
        after = deepcopy(before)
        after["cursor"]["firstBatch"].append(SPARSE)
        refused = {"ok": 0, "code": 323, "codeName": "APIStrictError", "errmsg": "invalid option"}
        built = {"ok": 1, "numIndexesBefore": 1, "numIndexesAfter": 2}
        for result, valid, invalid in ((refused, before, after), (built, after, before)):
            env = {}
            check(create.expect, result, env)
            with self.assertRaisesRegex(Violation, "inconsistent outcomes"):
                check(listing.expect, invalid, env)
            check(listing.expect, valid, env)
        check(create.review.expect, refused, {})
        check(listing.review.expect, before, {})
        with self.assertRaises(Violation):
            check(create.review.expect, built, {})
        with self.assertRaisesRegex(ValueError, "paired"):
            contract.validate([replace(plan, steps=plan.steps[:-1])], contract.rulebook())
        with self.assertRaisesRegex(ValueError, "top-level"):
            list(contract.handles([listing.expect]))
