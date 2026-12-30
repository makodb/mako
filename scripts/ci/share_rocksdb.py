"""Share Cargo's bundled RocksDB only across compatible replication builds."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tomllib


def native_inputs(manifest):
    # Commands run from the same directory with the same compiler settings.
    # A profile override can still change cc's OPT_LEVEL or DEBUG.
    for key, value in os.environ.items():
        if key.startswith('CARGO_PROFILE_TEST_') and os.environ.get(key.replace('_TEST_', '_DEV_', 1)) != value:
            return set()
    profiles = tomllib.loads(manifest.read_text()).get('profile', {})
    for name in ('dev', 'test'):
        profile = profiles.get(name, {})
        if {'inherits', 'debug', 'opt-level', 'build-override'} & profile.keys():
            return set()
        if any(key == '*' or 'librocksdb-sys' in key for key in profile.get('package', {})):
            return set()

    # Compare the pinned native sources, codecs and build tools, including
    # their registry checksums. Rust dependencies remain workspace-specific.
    names = {'librocksdb-sys', 'lz4-sys', 'libz-sys', 'bzip2-sys', 'zstd-sys', 'cc', 'rustflags'}
    packages = tomllib.loads(manifest.with_name('Cargo.lock').read_text())['package']
    return {(p['name'], p['version'], p.get('source'), p.get('checksum'))
            for p in packages if p['name'] in names}


def share(events, build):
    # Never select from globbed build directories. They may include a
    # different profile, target or sanitizer from an earlier invocation.
    rocks = [e for e in events if '#librocksdb-sys@' in e.get('package_id', '')]
    [script] = [e for e in rocks if e['reason'] == 'build-script-executed']
    [library] = [e for e in rocks if e['reason'] == 'compiler-artifact' and 'lib' in e['target']['kind']]
    if script['package_id'] != library['package_id'] or 'static=rocksdb' not in script['linked_libs']:
        raise RuntimeError('expected one bundled static RocksDB build')
    archive = Path(script['out_dir'])/'librocksdb.a'
    include = Path(library['manifest_path']).parent/'rocksdb/include'
    inputs = native_inputs(Path('crates/Cargo.toml'))
    if not inputs or any(not checksum for _, _, _, checksum in inputs):
        print('Custom profile or unpinned native inputs, using separate Cargo builds', file=sys.stderr)
        return
    version = library['package_id'].split('@')[-1]
    expected = f"librocksdb-sys v{version} [{','.join(library['features'])}]"
    cluster, store, crates = 'src/cluster/Cargo.toml', 'src/deptran/raft/Cargo.toml', 'crates/Cargo.toml'
    for manifest in (cluster, store):
        if native_inputs(Path(manifest)) != inputs:
            print(f'{manifest}: different RocksDB inputs, using separate Cargo builds', file=sys.stderr)
            return

    # Cargo tests and examples include dev dependencies. Binaries use normal and build edges.
    # Match the selections in ci/replication.sh and cmake/RocksdbRuntime.cmake.
    bins = ['--edges', 'normal,build']
    for manifest, selection in [
        (cluster, []),
        (store, ['-p', 'raft-store', '--features', 'rocksdb']),
        (crates, ['-p', 'mako-test-ports', '-p', 'mako-rocksdb-store', '-p', 'sto-rocksdb', '-p', 'raft-host',
                  '--features', 'mako-rocksdb-store/test-hooks,sto-rocksdb/test-hooks,raft-host/test-hooks']),
        (crates, ['-p', 'mako-runtime', '-p', 'mako-rocksdb', '--features',
                  'mako-runtime/logging,mako-runtime/rocksdb-engine,mako-rocksdb/native-fixtures']),
        (crates, ['-p', 'mako-runtime', '--features', 'logging,rocksdb-engine,test-hooks']),
        (crates, ['-p', 'mako-runtime', '--no-default-features', '--features', 'logging,rocksdb-engine', *bins]),
        (crates, ['-p', 'mako-workloads', '--features', 'logging,rocksdb-engine', *bins]),
        (crates, ['-p', 'mako-rocksdb', '--features', 'rocksdb-engine']),
    ]:
        graph = subprocess.check_output(['cargo', 'tree', '--locked', '--manifest-path', manifest, *selection,
                                         '--invert', 'librocksdb-sys', '--depth', '0', '--format', '{p} [{f}]'],
                                        text=True).strip()
        if graph != expected:
            print(f'{manifest}: different RocksDB inputs (features), using separate Cargo builds', file=sys.stderr)
            return

    # Cargo watches ROCKSDB_LIB_DIR. Give changed archive contents a fresh
    # path so consumers regenerate bindings and relink after in-place builds.
    with archive.open('rb') as f:
        digest = hashlib.file_digest(f, 'sha256').hexdigest()
    directory = build.resolve()/'rocksdb'/digest
    directory.mkdir(exist_ok=True, parents=True)
    for original in (archive, include):
        link = directory/original.name
        if link.is_symlink():
            link.unlink()
        link.symlink_to(original.resolve(strict=True))
    return directory


if __name__ == '__main__':
    directory = share(map(json.loads, sys.stdin), Path(sys.argv[1]))
    if directory:
        print(directory)
