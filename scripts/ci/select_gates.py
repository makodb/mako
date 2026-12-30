#!/usr/bin/env python3
"""Select correctness jobs by owned source. Schedules/manual runs select all.

Unknown source/build paths fail toward coverage; docs alone need no builds.
The upper suite is independent of component compilation. Shared contracts
trigger their adapter/component suites as well as the upper check.
"""
import argparse
import json
import os
import subprocess

NAMES = ('upper','components','masstree_tx','replication','srpc','integration','extended','miri','raft_proofs')
CONTRACTS = ('crates/sto-core/src/protocol/contracts.rs', 'crates/sto-core/src/protocol/wire.rs', 'crates/sto-core/src/protocol/verified/',
             'crates/sto-core/src/protocol/range_lock.rs', 'src/cluster/range_lock.rs',
             'crates/mako-storage-api/', 'crates/shard-host-core/',
             'src/cluster/storage.rs','src/cluster/transfer.rs','src/cluster/types.rs')

def select(paths, event='pull_request'):
    gates = {name:event in ('schedule','workflow_dispatch') for name in NAMES}
    for path in paths:
        if path.startswith(('docs/','.claude/')) or path.endswith('.md'):
            continue
        if path.startswith(('crates/sto-core/tests/protocol_', 'crates/sto-core/tests/legacy_coordinator.rs',)):
            gates['upper']=True
        elif path.startswith(('scripts/ci/weekly_performance.py','scripts/ci/test_weekly_performance.py')):
            # The selector job runs these small driver unit tests; benchmarks
            # remain weekly/manual even when their driver changes.
            continue
        elif path.startswith('tla/mako/'):
            gates['upper']=gates['extended']=True
        elif path.startswith(CONTRACTS):
            for name in ('upper','components','masstree_tx','replication','srpc','integration'): gates[name]=True
        elif path.startswith(('src/cluster/runtime', 'src/cluster/host',
                              'src/cluster/wire', 'src/cluster/metadata', 'src/cluster/rocks_metadata',
                              'src/cluster/lib.rs', 'src/cluster/Cargo.')):
            gates['upper']=gates['integration']=True
        elif path in ('scripts/upper_check.py', 'scripts/upper_protocol_proof.py'):
            gates['upper']=gates['raft_proofs']=True
        elif path.startswith(('crates/sto-core/src/protocol/','crates/sto-core/verification/','src/cluster/','tla/mako/',
                              'scripts/upper_', 'scripts/check_sto_boundary.py', 'ci/upper.sh')):
            gates['upper']=True
        elif path.startswith('crates/mako-runtime/'):
            # The runtime's test-hooks suite runs in replication.
            gates['replication']=gates['integration']=True
            if path in ('crates/mako-runtime/src/gateway_protocol.rs', 'crates/mako-runtime/tests/support/gateway_contract.rs'):
                gates['upper']=True
        elif path in ('src/deptran/raft/core/src/retention.rs', 'src/deptran/raft/core/src/lib.rs'):
            gates['upper']=gates['replication']=gates['integration']=gates['raft_proofs']=True
        elif path.startswith(('src/deptran/raft/', 'crates/raft-host/')):
            gates['replication']=gates['integration']=gates['raft_proofs']=True
        elif path.startswith(('scripts/raft_membership_proof.py', 'scripts/verus/')):
            gates['raft_proofs']=True
        elif path.startswith(('src/srpc/','third-party/rusty-cpp/','third-party/lion/')):
            gates['srpc']=gates['integration']=True
        elif path.startswith(('src/deptran/raft/','crates/raft-host/','crates/sto-rocksdb/',
                              'crates/mako-rocksdb-store/','ci/replication.sh','cmake/RocksdbRuntime.cmake')):
            gates['replication']=gates['integration']=True
        elif path.startswith(('crates/mako-workloads/','examples/','tests/')):
            gates['integration']=True
        elif path.startswith(('ci/masstree_engine.sh', 'cmake/MasstreeEngine.cmake',
                              'scripts/check_masstree_tx_component.py',
                              'scripts/tests/test_masstree_tx_component.py')):
            gates['components']=gates['masstree_tx']=gates['integration']=True
        elif path.startswith(('crates/sto-masstree/','crates/sto-masstree-api/',
                              'ci/masstree_tx.sh','cmake/MasstreeTransaction.cmake')):
            gates['masstree_tx']=gates['integration']=True
        elif path.startswith(('crates/sto-','crates/masstree/','crates/mtree-sys/',
                              'src/masstree/','src/sto/')):
            gates['components']=gates['masstree_tx']=gates['integration']=True
            if path.startswith(('crates/sto-core/','crates/sto-test-datatypes/')): gates['miri']=gates['upper']=True
            if path.startswith('crates/sto-core/'): gates['replication']=True
        else:
            for name in NAMES: gates[name]=True
    return gates

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--event',required=True)
    parser.add_argument('--base',default='')
    parser.add_argument('--head',default='HEAD')
    args=parser.parse_args()
    paths=[]
    event=args.event
    if event not in ('schedule','workflow_dispatch'):
        if not args.base or set(args.base)=={'0'}:
            event='workflow_dispatch'
        else:
            paths=subprocess.check_output(['git','diff','--name-only','--no-renames',args.base,args.head],text=True).splitlines()
    gates=select(paths,event)
    print(json.dumps({'paths':paths,'gates':gates},indent=2))
    if os.environ.get('GITHUB_OUTPUT'):
        with open(os.environ['GITHUB_OUTPUT'],'a') as output:
            for name,value in gates.items(): output.write(f'{name}={str(value).lower()}\n')
if __name__=='__main__': main()
