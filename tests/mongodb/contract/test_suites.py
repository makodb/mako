"""Focused checks must use the same histories as full conformance runs."""

from collections import Counter
import unittest

import contract
from mongo80 import hashed_cases, replica
from mongo80 import fusion_cases
from mongo80 import angle_cases
from mongo80 import sampling_cases
from mongo80 import redaction_cases
from mongo80 import graph_cases
from mongo80 import quantile_cases
from mongo80 import gap_cases
from mongo80 import series_cases
from mongo80 import reduction_cases
from mongo80 import date_math_cases
from mongo80 import date_form_cases
from mongo80 import calendar_cases
from mongo80 import binary_cases
from mongo80 import conversion_cases
from mongo80 import pattern_cases
from mongo80 import text_transform_cases
from mongo80 import text_cases
from mongo80 import default_admission, expiry, pool_events, redistribution, retention
from mongo80 import array_cases, bucket_cases, facet_cases, join_cases, numeric_cases, numeric_order_cases
from mongo80 import object_cases, window_cases


class SuiteTests(unittest.TestCase):
    def test_every_suite_can_be_selected_on_the_command_line(self):
        import main
        parser = main.command_line()
        for suite in contract._suites():
            with self.subTest(suite=suite):
                args = parser.parse_args(["run", "durable", "--suite", suite, "--offline"])
                self.assertEqual(args.suite, suite)

    def test_every_suite_uses_the_unique_plan_for_its_gate(self):
        suites = contract._suites()
        full = {h.name: h for h in suites["all"]}
        import native_links
        from mongo80 import driver_helpers
        from mongo80 import fail_points, pool_faults, pool_supplement, server_discovery, server_faults, server_routers
        observers = {h.name: h for h in pool_events.histories() + pool_supplement.histories()}
        self.assertTrue(full.keys().isdisjoint(observers))
        self.assertEqual(len(observers), len(pool_events.CASES) + len(pool_supplement.histories()))
        self.assertCountEqual(observers.keys(), [p.name for p in suites["pool-events"]])
        controls = {h.name: h for h in fail_points.histories()}
        self.assertTrue((full.keys() | observers.keys()).isdisjoint(controls))
        self.assertCountEqual(controls.keys(), [p.name for p in suites[fail_points.SUITE]])
        from mongo80 import adaptive_retries, transaction_backoff, transaction_timeout
        from mongo80 import bulk_faults, insert_details, maintenance, retry_members, retry_sequences, stream_recovery
        from mongo80 import server_retry_clocks
        native = {p.name: p for p in [server_faults.bootstrap(), *native_links.registered().values(),
                                    *maintenance.controlled(), *bulk_faults.histories(), insert_details.native(),
                                    *stream_recovery.histories(), *retry_sequences.histories(),
                                    *server_retry_clocks.histories(),
                                    *retry_members.histories(), *adaptive_retries.histories(),
                                    *transaction_backoff.histories(), *transaction_timeout.histories()]}
        self.assertTrue((full.keys() | observers.keys() | controls.keys()).isdisjoint(native))
        self.assertCountEqual(native.keys(), [p.name for p in suites[server_faults.SUITE]])
        from mongo80 import router_retries, stream_router_faults
        routers = {p.name: p for p in [server_routers.bootstrap(), *native_links.routers().values(),
                                     *stream_router_faults.histories(), *router_retries.histories()]}
        self.assertTrue((full.keys() | observers.keys() | controls.keys() | native.keys()).isdisjoint(routers))
        self.assertCountEqual(routers.keys(), [p.name for p in suites[server_routers.SUITE]])
        from mongo80 import retry_pool
        discovery = {p.name: p for p in [*native_links.discovery().values(), *retry_pool.histories()]}
        self.assertTrue((full.keys() | observers.keys() | controls.keys() | native.keys()
                         | routers.keys()).isdisjoint(discovery))
        self.assertCountEqual(discovery.keys(), [p.name for p in suites[server_discovery.SUITE]])
        controlled = {p.name: p for p in pool_faults.histories()}
        self.assertTrue((full.keys() | observers.keys() | controls.keys() | native.keys()
                         | routers.keys() | discovery.keys()).isdisjoint(controlled))
        self.assertCountEqual(controlled.keys(), [p.name for p in suites[pool_faults.SUITE]])
        helpers = {p.name: p for p in contract.helper_programs()}
        self.assertTrue(all(helpers.keys().isdisjoint(registry) for registry in
                            (full, observers, controls, native, routers, discovery, controlled)))
        self.assertCountEqual(helpers, [p.name for p in suites[driver_helpers.SUITE]])
        self.assertEqual(len(full), len(suites["all"]))
        separate = {m.SUITE: {p.name: p for p in contract.voter_cases(m)} for m in contract.VOTER_CONTROLS}
        separate[contract.member_discovery.SUITE].update({p.name: p for p in contract.member_scan.histories()})
        api = contract.required_api
        separate[api.SUITE] = {p.name: p for p in (*api.histories(), api.authenticated())}
        separate[contract.sync_chaining.SUITE].update(
            {p.name: p for p in contract.isolation_client.histories()})
        model = contract.resharding_fields
        separate[model.CONTROL] = {p.name: p for p in model.controlled()}
        lb = contract.balanced
        separate[lb.SUITE] = {p.name: p for p in (*lb.wire_cases(), lb.client())}
        logged = contract.balanced_logs
        separate[logged.SUITE] = {p.name: p for p in logged.histories()}
        vault = contract.key_vault
        qe = contract.queryable
        separate[qe.SUITE] = {p.name: p for p in (qe.bootstrap(), *contract.queryable_programs())}
        separate[contract.oidc.SUITE] = {p.name: p for p in contract.oidc.histories()}
        separate[vault.SUITE] = {p.name: p for p in (*vault.bootstraps(), *contract.vault_programs())}
        self.assertEqual(set(separate), set(contract.PRIVATE_SUITES))
        auth = contract.auth_retries
        separate[auth.SUITE] = {p.name: p for p in (auth.bootstrap(), *auth.histories())}
        monitor = contract.auth_monitor
        separate[monitor.SUITE] = {p.name: p for p in contract.monitoring_programs()}
        proxied = contract.lb_programs
        separate[proxied.SUITE] = {p.name: p for p in (proxied.bootstrap(), *proxied.histories())}
        for label, schedules in separate.items():
            self.assertTrue(full.keys().isdisjoint(schedules))
            self.assertEqual(suites[label], list(schedules.values()))
        for name, plans in suites.items():
            with self.subTest(suite=name):
                self.assertTrue(plans)
                self.assertEqual(len({h.name for h in plans}), len(plans))
                registry = {"pool-events": observers, fail_points.SUITE: controls, driver_helpers.SUITE: helpers,
                            server_faults.SUITE: native, "bulk-faults": native, server_routers.SUITE: routers,
                            "stream-recovery": native,
                            "stream-router-faults": routers,
                            "retry-routers": routers,
                            "retry-sequences": native,
                            server_retry_clocks.SUITE: native,
                            "retry-members": native,
                            "adaptive-retries": native,
                            "transaction-backoff": native,
                            "transaction-timeout": native,
                            "retry-pool": discovery,
                            "transaction-pool": helpers,
                            "callback-results": helpers,
                            "vector-helpers": helpers,
                            "handshake-helpers": helpers,
                            "metadata-updates": helpers,
                            "plain-validation": helpers,
                            "router-selection": helpers,
                            "heartbeat-prose": helpers,
                            "sdam-monitors": helpers,
                            "timeout-batches": helpers,
                            "timeout-transactions": helpers,
                            "timeout-gridfs": helpers,
                            "timeout-streams": helpers,
                            "timeout-tailable": helpers,
                            "timeout-key-vault": helpers,
                            "oidc-human": helpers,
                            "trace-client": helpers,
                            "trace-fields": helpers,
                            "trace-errors": helpers,
                            "trace-cursors": helpers,
                            "catalog-deadlines": helpers,
                            "read-deadlines": helpers,
                            "deadline-options": helpers,
                            "session-deadlines": helpers,
                            "pool-queue": helpers,
                            "pool-lifetime": helpers,
                            "end-session": helpers,
                            "monitor-deadlines": helpers,
                            "socket-deadlines": helpers,
                            "search-helpers": helpers,
                            "pool-logging": helpers,
                            "cmap-programs": helpers,
                            "srv-validators": helpers,
                            "srv-rescans": helpers,
                            "retry-origin": helpers,
                            "selection-waiters": helpers,
                            "establishment-limits": helpers,
                            "scan-cooldown": helpers,
                            "foreground-checks": helpers,
                            "overload-options": helpers,
                            "prewrite-labels": helpers,
                            "service-certificates": helpers,
                            "reply-sections": helpers,
                            "pool-preparation": helpers,
                            "session-identities": helpers,
                            "ocsp-paths": helpers,
                            "ocsp-staples": helpers,
                            "scram-reconnect": helpers,
                            "oidc-files": helpers,
                            "oidc-providers": helpers,
                            "aws-conversation": helpers,
                            "aws-refresh": helpers,
                            "sfp-connectivity": helpers,
                            "retry-deadlines": helpers,
                            "generic-commands": helpers,
                            "dbrefs": helpers,
                            "uuid-binary": helpers,
                            "enumerate-collections": helpers,
                            "enumerate-catalog": helpers,
                            "ocsp": helpers,
                            "scram-negotiation": helpers,
                            "monitor-auth": helpers,
                            "secondary-seeds": helpers,
                            "selection-samples": helpers,
                            "max-staleness": helpers,
                            "socks-client": helpers,
                            "timeout-selection": helpers,
                            "timeout-handshakes": separate[monitor.SUITE],
                            "retry-cmap": helpers,
                            "insert-faults": native,
                            "crud-prose-faults": native,
                            "encryption-prose": {**separate[vault.SUITE], **separate[qe.SUITE]},
                            "vault-names": separate[qe.SUITE],
                            "encryption-options": separate[qe.SUITE],
                            server_discovery.SUITE: discovery, pool_faults.SUITE: controlled,
                            **separate}.get(name, full)
                for h in plans:
                    self.assertTrue(h.name in registry, f"{h.name} missing from the {name} registry")
                    self.assertEqual(h, registry[h.name], h.name)
        expected = Counter(h.name for label in ("wire", "client", "storage", "shard-analysis")
                           for h in suites[label])
        self.assertEqual(expected, Counter(full.keys()))

    def test_deletion_checks_reuse_short_delay_programs_and_leave_default_delay_in_full(self):
        setup, *plans = contract.compile_plans("deletion-tasks")
        self.assertEqual(setup, contract.owners.bootstrap())
        self.assertCountEqual([p.name for p in plans], ["dedicated_auto_cleanup", "dedicated_auto_watched",
                                                       "partition_drain_left_indexed_cleanup"])
        all_plans = {p.name: p for p in contract.compile_plans("all")}
        self.assertIn("dedicated_auto_complete", all_plans)
        for plan in plans:
            self.assertEqual(plan, all_plans[plan.name])
            self.assertTrue(any(contract.dedicated_auto.ORPHANS in s.rules for s in plan.steps))

    def test_fast_keeps_every_other_history_in_full_run_order(self):
        omitted = {h.name for h in contract.compile_plans("storage") + contract.compile_plans("read-limits")}
        omitted.add(expiry.observe().name)
        omitted.add(retention.schedule().name)
        omitted.update(h.name for h in contract.compile_plans("query-samples"))
        omitted.add("sampler_distribution")
        omitted.update(h.name for h in contract.compile_plans("shard-analysis"))
        omitted.update(h.name for h in contract.compile_plans("voters"))
        omitted.add(default_admission.PAIR)
        # The compaction history in replica-options still runs in the fast suite.
        omitted.update(("voter_admission", "voter_quorum_api"))
        for suite in ("operation-option-types", "bson-option-values", "session-read-prefs", "session-routers"):
            omitted.update(h.name for h in contract.compile_plans(suite) if h.profile == replica.VOTERS)
        omitted.update(h.name for h in contract.compile_plans("live-quorum"))
        omitted.update(h.name for h in contract.compile_plans("index-progress"))
        omitted.add(redistribution.automatic().name)
        omitted.add("move_complete")
        omitted.add("dedicated_load_move")
        omitted.add("dedicated_auto_complete")
        omitted.add("driver-collection_move")
        omitted.update(h.name for h in contract.compile_plans("recipient-option-types"))
        omitted.add(redistribution.unshard("explicit", True).name)
        omitted.update(h.name for h in redistribution.clients())
        expected = [h for h in contract.compile_plans("all") if h.name not in omitted]
        # Compare names first so a missing history cannot trigger a diff
        # of thousands of nested requests and expected replies.
        fast = contract.compile_plans("fast")
        self.assertEqual([h.name for h in fast], [h.name for h in expected])
        for actual, wanted in zip(fast, expected, strict=True):
            self.assertEqual(actual, wanted, wanted.name)
        self.assertIn(expiry.metrics(), expected)

    def test_selected_aggregation_families_have_exact_raw_and_driver_membership(self):
        families = {"facet": facet_cases, "buckets": bucket_cases, "joins": join_cases,
                    "hashed-keys": hashed_cases,
                    "fusion": fusion_cases,
                    "angles": angle_cases,
                    "sampling": sampling_cases,
                    "redaction": redaction_cases,
                    "graph": graph_cases,
                    "quantiles": quantile_cases,
                    "gaps": gap_cases,
                    "series": series_cases,
                    "reductions": reduction_cases,
                    "date-math": date_math_cases,
                    "date-forms": date_form_cases,
                    "calendar": calendar_cases,
                    "binary": binary_cases,
                    "conversions": conversion_cases,
                    "patterns": pattern_cases,
                    "strings": text_transform_cases,
                    "text-units": text_cases,
                    "array-expressions": array_cases, "object-expressions": object_cases,
                    "numeric": numeric_cases, "numeric-order": numeric_order_cases, "windows": window_cases}
        for name, cases in families.items():
            with self.subTest(suite=name):
                expected = [*cases.histories(), *cases.clients()]
                if name == "array-expressions":
                    expected.extend([*cases.set_histories(), *cases.set_clients()])
                self.assertCountEqual([h.name for h in contract.compile_plans(name)],
                                      [h.name for h in expected])
