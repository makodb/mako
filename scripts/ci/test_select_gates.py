import unittest
from select_gates import BOOTSTRAP, CONTROL_SOURCES, select

class Selection(unittest.TestCase):
    def test_upper_change_does_not_run_components(self):
        for path in ('crates/sto-core/tests/protocol_delivery.rs','crates/sto-core/tests/legacy_coordinator.rs'):
            self.assertEqual({k for k,v in select([path]).items() if v},{'upper'})
    def test_shared_contract_checks_both_sides(self):
        for path in ('crates/sto-core/src/protocol/contracts.rs', 'crates/sto-core/src/protocol/range_lock.rs',
                     'src/cluster/range_lock.rs'):
            result=select([path])
            for name in ('upper','components','masstree_tx','srpc','replication','integration'): self.assertTrue(result[name])
    def test_srpc_keeps_its_own_suite(self):
        result=select(['src/srpc/src/client.rs'])
        self.assertTrue(result['srpc']); self.assertFalse(result['upper']); self.assertFalse(result['components'])
    def test_masstree_transaction_changes_have_their_own_component_gate(self):
        for path in ('crates/sto-masstree/src/lib.rs', 'crates/sto-masstree-api/tests/native_api.rs',
                     'ci/masstree_tx.sh', 'cmake/MasstreeTransaction.cmake'):
            self.assertEqual({k for k,v in select([path]).items() if v}, {'masstree_tx','integration'})
    def test_shared_core_and_index_changes_check_the_adapter(self):
        for path in ('crates/sto-core/src/transaction.rs','crates/masstree/src/lib.rs','src/masstree/masstree.hh',
                     'ci/masstree_engine.sh', 'cmake/MasstreeEngine.cmake',
                     'scripts/check_masstree_tx_component.py'):
            result=select([path])
            for name in ('components','masstree_tx','integration'): self.assertTrue(result[name])
    def test_runtime_changes_select_the_hooks_suite(self):
        for path in ('crates/mako-runtime/src/log.rs', 'crates/mako-runtime/tests/rebuild.rs'):
            self.assertEqual({k for k,v in select([path]).items() if v}, {'replication','integration'})
    def test_moved_canonical_sources_keep_their_upper_proofs_and_scenarios(self):
        for path in ('crates/mako-runtime/src/gateway_protocol.rs', 'crates/mako-runtime/tests/support/gateway_contract.rs'):
            self.assertEqual({k for k,v in select([path]).items() if v}, {'upper','replication','integration'})
        for path in ('src/deptran/raft/core/src/retention.rs', 'src/deptran/raft/core/src/lib.rs'):
            self.assertEqual({k for k,v in select([path]).items() if v}, {'upper','extended','replication','integration','raft_proofs'})
    def test_bootstrap_publication_keeps_its_component_jobs(self):
        for path in ('crates/mako-runtime/src/log_ownership.rs', 'crates/sto-rocksdb/src/directory.rs',
                     'crates/sto-rocksdb/src/creation_core.rs', 'crates/sto-rocksdb/src/directory/creation.rs',
                     'crates/raft-host/src/durable.rs', 'crates/raft-host/src/bootstrap_core.rs',
                     'crates/raft-host/verification/bootstrap_prefix.rs', 'src/deptran/raft/store/src/journal.rs'):
            jobs = {'upper', 'extended', 'replication', 'integration'}
            if 'raft/' in path or 'raft-host/' in path:
                jobs.add('raft_proofs')
            self.assertEqual({k for k,v in select([path]).items() if v}, jobs, path)

    def test_shared_clock_and_occ_contract_check_both_storage_adapters(self):
        for path in ('crates/sto-core/src/clock/mod.rs', 'crates/sto-core/src/object.rs'):
            result=select([path])
            for name in ('upper','components','masstree_tx','replication','integration'): self.assertTrue(result[name])
    def test_raft_safety_changes_select_separate_proof_gate(self):
        for path in ('src/deptran/raft/core/src/node.rs', 'crates/raft-host/src/runtime_membership.rs'):
            self.assertEqual({k for k,v in select([path]).items() if v},
                             {'replication','integration','raft_proofs'})
        for path in ('scripts/raft_membership_proof.py','scripts/verus/verified_functions.txt'):
            self.assertEqual({k for k,v in select([path]).items() if v}, {'raft_proofs'})
    def test_shared_proof_tools_select_all_proof_gates(self):
        for path in ('scripts/upper_check.py', 'scripts/upper_protocol_proof.py'):
            self.assertEqual({k for k,v in select([path]).items() if v}, {'upper','extended','raft_proofs'})
        for path in (*BOOTSTRAP, *CONTROL_SOURCES, 'ci/upper.sh', 'ci/native_rust.sh',
                     'src/cluster/epoch_admission.rs', 'crates/sto-core/src/protocol/verified/sessions.rs'):
            gates = select([path])
            self.assertTrue(gates['upper'] and gates['extended'], path)
    def test_unknown_build_change_selects_all(self):
        self.assertTrue(all(select(['Cargo-new-config.toml']).values()))
    def test_scheduled_and_manual_select_all(self):
        for event in ('schedule','workflow_dispatch'): self.assertTrue(all(select([],event).values()))
    def test_independent_models_keep_their_extended_check(self):
        self.assertTrue(select(['tla/mako/src/sharding.rs'])['extended'])
    def test_performance_driver_does_not_trigger_benchmarks_or_native_builds(self):
        self.assertFalse(any(select(['scripts/ci/weekly_performance.py']).values()))
    def test_docs_do_not_build(self):
        self.assertFalse(any(select(['docs/developer/upper-layer-contracts.md']).values()))

if __name__=='__main__': unittest.main()
