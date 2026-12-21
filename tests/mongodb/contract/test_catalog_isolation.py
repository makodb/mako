from dataclasses import replace
import unittest

import contract
from mongo80 import encrypted_metadata as meta
import run


class CatalogIsolationTests(unittest.TestCase):
    def test_check_reuse_only_inside_one_shared_deployment(self):
        wire = meta.declaration("keyId")
        client = meta.declare()
        self.assertEqual(len(list(run.deployments([wire, client]))), 1)
        name = wire.steps[0].request["$db"]
        alias = replace(client.steps[0], request={**client.steps[0].request, "database": name})
        changed = replace(client, steps=(alias, *client.steps[1:]))
        with self.assertRaisesRegex(ValueError, "shared private database"):
            list(run.deployments([wire, changed]))
        self.assertEqual(len(list(run.deployments([wire, replace(changed, profile="configured")]))), 2)

    def test_rename_reserves_source_and_destination(self):
        wire = meta.declaration("path")
        rename = {"renameCollection": "catalog_a.old", "to": "catalog_b.new", "$db": "admin"}
        move = replace(wire.steps[0], request=rename)
        plan = replace(wire, steps=(move,))
        self.assertEqual(set(run.private_catalogs(plan)), {"catalog_a", "catalog_b"})

    def test_full_schedule_has_independent_catalogs(self):
        self.assertTrue(list(run.deployments(contract.compile_plans("all"))))
