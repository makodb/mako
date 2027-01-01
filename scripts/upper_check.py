#!/usr/bin/env python3
"""Complete upper-layer positives, selected semantic controls and small scenarios.

Default wall deadline: 300s, including tool extraction and Cargo. --bootstrap
only warms downloads/build products, never supplies a passing check. Logs and a
JSON report live under $BUILD_DIR/upper/runs. No result is reused across runs.
--extended-controls runs the extended crash-prefix mutations and both of their
full original proofs, plus the smaller control roots on unmodified sources.
It has the same deadline and separate diagnostics.
"""
from pathlib import Path
import argparse
import ast
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import tempfile
import threading
import time
import zipfile
from collections.abc import Callable
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from contextlib import nullcontext
from dataclasses import dataclass
from functools import partial

from process_groups import adopt_children, kill_group, reap_group

ROOT = Path(__file__).resolve().parents[1]
BUILD = Path(os.environ.get('BUILD_DIR', ROOT/'build_docker')).resolve()
ALLOWED = set('sto-core mako-sharding shard-host-core arc-swap rustversion trybuild glob target-triple termcolor winapi-util windows-sys windows-link serde_json itoa memchr zmij toml toml_datetime toml_parser toml_writer serde_spanned winnow bincode serde serde_bytes serde_core serde_derive proc-macro2 unicode-ident quote syn synstructure convert_case verus_builtin verus_builtin_macros verus_syn verus_prettyplease verus_state_machines_macros vstd indexmap equivalent hashbrown parking_lot lock_api scopeguard parking_lot_core cfg-if libc smallvec'.split())
ALLOWED.update(('mako-storage-api', 'mako-rocksdb'))
# Only STO protocol builds use the journal digest. Check its entire additional
# Cargo closure, including versions and features, without widening sharding.
JOURNAL_HASH = {
    'sha2': 'v0.10.9 [default,std]',
    'cpufeatures': 'v0.2.17 []',
    'digest': 'v0.10.7 [alloc,block-buffer,core-api,default,std]',
    'block-buffer': 'v0.10.4 []',
    'generic-array': 'v0.14.7 [more_lengths]',
    'typenum': 'v1.20.1 []',
    'version_check': 'v0.9.5 []',
    'crypto-common': 'v0.1.7 [std]',
}
TEST_PORTS = f"mako-test-ports v0.1.0 ({ROOT/'crates/mako-test-ports'}) []"
PACKAGES = ['-p','shard-host-core','-p','mako-storage-api','-p','mako-rocksdb']
VERSION = '0.2026.08.02.b677dd5'
SHA = '4c769256e888ee84bde85aae44d95c46bccbb8cf70e1d09f537b0d05fe965dee'
SUMMARY = re.compile(r'verification results:: (\d+) verified, (\d+) errors')
FAILURES = ('assertion failed','postcondition not satisfied','precondition not satisfied','invariant not satisfied')
INVALID = ('error[E','Resource limit','resource limit','internal compiler error')

def validate_proof(result, reject=False, minimum=1):
    summary = SUMMARY.search(result.stdout)
    if reject:
        valid = (result.returncode == 1 and summary and int(summary[2]) > 0
                 and any(s in result.stdout for s in FAILURES) and not any(s in result.stdout for s in INVALID))
    else:
        valid = result.returncode == 0 and summary and int(summary[1]) >= minimum and int(summary[2]) == 0
    if not valid:
        raise RuntimeError('expected semantic rejection' if reject else 'complete positive proof did not pass')

def audit_tree(output, journal=False, *, port_users=''):
    seen = set()
    for line in output.splitlines():
        if not line.strip(): continue
        match = re.match(r'([\w-]+) v[^ ]+.*?\[([^\]]*)\]', line)
        if journal and match and match[1] in JOURNAL_HASH:
            if line.removesuffix(' (*)') != match[1] + ' ' + JOURNAL_HASH[match[1]]:
                raise RuntimeError(f'unreviewed journal digest dependency: {line}')
        elif line.removesuffix(' (*)') == TEST_PORTS:
            # A flat tree hides edge kinds. Require the complete list of
            # direct users, even when there is also a legitimate dev edge.
            if port_users.splitlines() != ['mako_test_ports', '[dev-dependencies]', '`-- mako_rocksdb']:
                raise RuntimeError('mako-test-ports is only reviewed for mako-rocksdb tests')
        elif not match or match[1] not in ALLOWED:
            raise RuntimeError(f'unreviewed upper dependency: {line}')
        if match[1] == 'mako-sharding' and set(match[2].split(',')) != {'protocol'}:
            raise RuntimeError('upper sharding must enable only protocol')
        seen.add(match[1])
    if not seen: raise RuntimeError('empty dependency graph')
    if journal and not seen.issuperset(JOURNAL_HASH):
        raise RuntimeError('incomplete journal digest dependency closure')
    return sorted(seen)

def audit_dependencies(run, name, selection):
    graph = ['cargo', 'tree', '--locked', *selection, '-e', 'normal,build,dev']
    tree = run(name+'-dependencies', [*graph, '--prefix', 'none', '--format', '{p} [{f}]'], machine=True)
    users = ''
    if name == 'workspace' and TEST_PORTS in tree.stdout:
        users = run('test-ports-users', [*graph, '--invert', 'mako-test-ports', '--depth', '1',
                                        '--charset', 'ascii', '--format', '{lib}'], machine=True).stdout
    return audit_tree(tree.stdout, journal=name in ('distributed-sto', 'workspace'), port_users=users)

def source_inputs():
    files={ROOT/'crates/replica_address.rs'}
    for directory in ('src/cluster','tla/mako/src','crates/sto-core',
                      'crates/shard-host-core','crates/mako-storage-api','crates/mako-rocksdb','crates/mako-test-ports',
                      'crates/sto-rocksdb/verification'):
        files.update(p for p in (ROOT/directory).rglob('*') if p.is_file() and p.suffix in ('.rs','.toml','.lock'))
    import upper_protocol_proof as core
    files.update(ROOT/p for p in core.ADAPTERS)
    files.add(core.RETENTION)
    files.add(ROOT/core.CREATION_CORE)
    files.add(core.HISTORY_ROOT/'src/history_core.rs')
    files.add(core.HISTORY_ROOT/'src/lib.rs')
    files.add(core.HISTORY_ROOT/'Cargo.toml')
    files.update(core.BOOTSTRAP_ROOT/p for p in (*core.BOOTSTRAP_FILES, 'src/lib.rs', 'Cargo.toml'))
    files.add(ROOT/'crates/mako-runtime/tests/support/gateway_contract.rs')
    files.update(ROOT/p for p in ('crates/Cargo.toml','crates/Cargo.lock','scripts/upper_check.py',
        'scripts/upper_protocol_proof.py','scripts/process_groups.py','scripts/check_sto_boundary.py','scripts/native_sharding_proof_sources.py',
        'scripts/shard_host_core_proof.py','scripts/shard_host_core_trusted.txt',
        'tla/mako/scripts/verify_controls.py','ci/upper.sh','ci/native_rust.sh'))
    return {str(p.relative_to(ROOT)):hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(files)}


class Stages:
    """One deadline and one set of owned process groups for the entire gate."""

    def __init__(self, output, env, deadline, stages):
        adopt_children()
        self.output = output
        self.env = env
        self.deadline = deadline
        self.stages = stages
        self.lock = threading.Lock()
        self.active = set()
        self.stopped = False
        self.index = 0

    def stop(self):
        # Serialize cancellation with launch. A worker preparing a mutant
        # must not start a new verifier after its peers have been stopped.
        with self.lock:
            self.stopped = True
            for process in self.active:
                if process.returncode is None:
                    kill_group(process)

    def start(self, name, command, cwd, stderr):
        with self.lock:
            begin = time.monotonic()
            if self.stopped:
                raise RuntimeError('upper cancelled')
            if begin >= self.deadline:
                raise TimeoutError(f'{name}: upper wall deadline exhausted')
            log = self.output/(str(self.index)+'-'+re.sub('[^a-zA-Z0-9_-]+', '-', name)+'.log')
            self.index += 1
            print(f'upper: {name}', flush=True)
            # A grandchild inheriting stdout must not prevent noticing an
            # early exit of the command. Keep machine-readable stdout separate.
            with log.open('w') as stream:
                process = subprocess.Popen(command, cwd=cwd, env=self.env, text=True,
                                           stdout=stream, stderr=stderr or subprocess.STDOUT,
                                           start_new_session=True)
            self.active.add(process)
            return process, log, begin

    def __call__(self, name, command, cwd=ROOT, expected=0, machine=False):
        with tempfile.TemporaryFile(mode='w+') if machine else nullcontext() as stderr:
            process, log, begin = self.start(name, command, cwd, stderr)
            try:
                process.wait(timeout=self.deadline-time.monotonic())
            except BaseException as error:
                kill_group(process)
                process.wait()
                if isinstance(error, subprocess.TimeoutExpired):
                    raise TimeoutError(f'{name}: upper wall deadline exhausted; {log}') from error
                raise
            finally:
                reap_group(process)
                with self.lock:
                    self.active.remove(process)
                    stage = {'name': name, 'seconds': round(time.monotonic()-begin, 3),
                             'exit': process.returncode, 'log': log.name}
                    self.stages.append(stage)
                stdout = log.read_text()
                if machine:
                    stderr.seek(0)
                    with log.open('a') as stream:
                        stream.write(stderr.read())
        print(f"upper: {name}: {stage['seconds']}s", flush=True)
        if expected is not None and process.returncode != expected:
            raise RuntimeError(f'{name} failed; {log}\n{stdout[-5000:]}')
        return subprocess.CompletedProcess(command, process.returncode, stdout)


@dataclass(frozen=True)
class Step:
    name: str
    check: Callable[[], None]
    cpus: int = 1
    during_load: bool = False


def schedule(steps, workers, stop):
    """Start in priority order, check completions in any order, never queue a backlog."""
    todo = iter(steps)
    step = next(todo, None)
    active = {}
    free = workers
    loading = True
    with ThreadPoolExecutor(max_workers=workers) as pool:
        try:
            while step or active:
                while step and len(active) < workers:
                    if not 1 <= step.cpus <= workers:
                        raise ValueError(f'{step.name}: invalid CPU budget {step.cpus}')
                    # Verus loads the sharding crate on one thread. Other
                    # invocations loading that same crate can use the idle
                    # cores. Charge all solver threads before refilling.
                    if step.cpus > free and not (loading and step.during_load and step.cpus == 1):
                        break
                    active[pool.submit(step.check)] = step
                    free -= step.cpus
                    step = next(todo, None)
                loading = False
                done, _ = wait(active, return_when=FIRST_COMPLETED)
                for future in done:
                    finished = active.pop(future)
                    free += finished.cpus
                    try:
                        future.result()
                    except (Exception, SystemExit) as error:
                        if str(error).startswith(finished.name):
                            raise
                        raise RuntimeError(f'{finished.name}: {error}') from error
        except BaseException:
            stop()
            for future in active:
                future.cancel()
            raise


def verification_steps(workers, host, core, proof, scenarios, *, extended_controls=False):
    def positive(name, entry, minimum, threads=1):
        return Step(name, partial(proof, name, entry, minimum=minimum, threads=threads), threads)

    def negative(control, *, during_load=False):
        return Step(control.name, partial(control.check, proof), during_load=during_load)

    # Every control still needs a semantic rejection and every original
    # still needs its full positive proof, in either completion order.
    tree = ast.parse((ROOT/'tla/mako/scripts/verify_controls.py').read_text())
    native = next(ast.literal_eval(n.value) for n in tree.body if isinstance(n, ast.Assign)
                  and any(isinstance(t, ast.Name) and t.id == 'NATIVE_CONTROLS' for t in n.targets))
    sources = {str(p.relative_to(ROOT)): p for p in (ROOT/'src/cluster').iterdir()}
    for path in ('crates/shard-host-core/src', 'crates/sto-core/src/protocol/verified', 'tla/mako/src'):
        sources[path] = ROOT/path
    sharding = [
        core.Control(name, filename, before, after, *target, 'src/cluster/lib.rs', sources)
        for name, filename, before, after, target in (native[0], native[8], *core.RANGE_BRIDGE_CONTROLS)
    ]

    if extended_controls:
        # Repeat the full proof for each crash family. Also check every
        # reduced module root against its unmodified production source.
        yield positive('resumable-bootstrap', core.BOOTSTRAP_ENTRY, 38)
        yield positive('raft-log-retention', core.RETENTION_ENTRY, 23)
        crashes = [*core.controls(crash_prefix=True), *core.bootstrap_controls(crash_prefix=True)]
        originals = {}
        for control in (*sharding, *core.controls(), *core.bootstrap_controls(), *core.history_controls(), *crashes):
            if control.module in core.CONTROL_IMPORTS:
                originals.setdefault(control.module, control)
        for module, control in originals.items():
            yield Step('original-' + module, partial(control.check, proof, original=True))
        yield from map(negative, crashes)
        return

    # Start the full crate and its slowest controls first. The controls
    # load only the modules required by their selected functions.
    # Once the solvers are busy, reserve three of four CPUs (six of eight).
    threads = max(1, 3 * workers // 4)
    yield positive('production-sharding', 'src/cluster/lib.rs', 1654, threads)

    for control in sharding:
        yield negative(control, during_load=True)

    yield positive('distributed-sto-decisions', core.ENTRY, 167)
    yield Step('scenarios', scenarios)
    yield positive('resumable-bootstrap', core.BOOTSTRAP_ENTRY, 38)
    yield positive('storage-host-core', host.ENTRY, 40)
    yield from map(negative, core.controls())
    yield positive('historical-version-policy', core.HISTORY_ENTRY, 55)
    yield positive('historical-scalar-coordinator', core.LEGACY_ENTRY, 10)
    yield from map(negative, core.bootstrap_controls())
    yield positive('raft-log-retention', core.RETENTION_ENTRY, 23)
    yield from map(negative, core.history_controls())
    sources = {str(p.relative_to(ROOT)): p for p in (host.CRATE/'src').iterdir()}
    for i in (0, 3):
        name, filename, before, after, target = host.CONTROLS[i]
        control = core.Control(name, 'crates/shard-host-core/'+filename, before, after,
                               *target, host.ENTRY, sources)
        yield negative(control)
    yield from map(negative, core.registry_controls())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--bootstrap', action='store_true')
    mode.add_argument('--extended-controls', action='store_true',
                      help='extended job for crash-prefix controls and original modules')
    parser.add_argument('--cpus', type=int, default=os.environ.get('MAKO_UPPER_CPUS', '4'),
                        help='logical CPU budget for Cargo and Verus; default MAKO_UPPER_CPUS or 4')
    args = parser.parse_args()
    if args.cpus < 1:
        parser.error('--cpus must be a positive integer')
    if not (Path('/.dockerenv').exists() or Path('/run/.containerenv').exists()):
        raise SystemExit('Use ./docker_build.sh ci upper')
    os.chdir(ROOT)
    # Let the same cancellation path clean up separate command sessions
    # when CI terminates this process.
    def terminate(signum, frame):
        raise SystemExit(f'upper interrupted by {signal.Signals(signum).name}')
    signal.signal(signal.SIGTERM, terminate)
    # All descendants share this CPU budget, including rustc/Z3. Respect a
    # smaller affinity mask imposed by the container or calling process.
    cpus = sorted(os.sched_getaffinity(0))[:args.cpus]
    workers = len(cpus)
    os.sched_setaffinity(0, cpus)
    started = time.monotonic()
    budget = 1800 if args.bootstrap else 300
    runs = BUILD/'upper/runs'; runs.mkdir(parents=True,exist_ok=True)
    output = Path(tempfile.mkdtemp(prefix=time.strftime('%Y%m%dT%H%M%S')+'-',dir=runs))
    report = {'passed':False,'bootstrap':args.bootstrap,'extended_controls':args.extended_controls,'cpu_affinity':cpus,
              'requested_cpus':args.cpus,'workers':workers,'budget_seconds':budget,'stages':[]}
    print(f'upper: using {workers} logical CPUs; requested {args.cpus}', flush=True)
    env = {k:v for k,v in os.environ.items() if not k.startswith('MAKO_MTREE')}
    env.update(CC='/bin/false',CXX='/bin/false',CARGO_BUILD_JOBS=str(workers), CARGO_TARGET_DIR=str(BUILD/'upper/target'))
    tools_dir=None
    try:
        run = Stages(output, env, started + budget, report['stages'])
        report['revision']=run('revision',['git','rev-parse','HEAD']).stdout.strip()
        report['diff_sha256']=hashlib.sha256(run('working-diff',['git','diff','--ignore-submodules=all','HEAD']).stdout.encode()).hexdigest()
        # Include new source files, not just a clean-HEAD assertion.
        untracked=run('new-files',['git','ls-files','--others','--exclude-standard']).stdout.splitlines()
        report['untracked_sha256']={p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in untracked if (ROOT/p).is_file()}
        rust=run('compiler',['rustc','--version']).stdout.strip(); report['rustc']=rust
        if not rust.startswith('rustc 1.97.1 '): raise RuntimeError('pinned Verus requires Rust 1.97.1')
        sysroot=run('sysroot',['rustc','--print','sysroot']).stdout.strip()
        env.update(VERUS_USE_RUSTUP='0',VERUS_SYSROOT=sysroot,LD_LIBRARY_PATH=sysroot+'/lib:'+env.get('LD_LIBRARY_PATH',''))
        cache=BUILD/'proof-tools'; cache.mkdir(parents=True,exist_ok=True)
        archive=cache/f'verus-{VERSION}-x86-linux.zip'
        if not archive.exists():
            run('download-verifier',['curl','--fail','--location','--proto','=https','--tlsv1.2',f'https://github.com/verus-lang/verus/releases/download/release/{VERSION}/{archive.name}','--output',str(archive)+'.download'])
            Path(str(archive)+'.download').replace(archive)
        if hashlib.sha256(archive.read_bytes()).hexdigest()!=SHA: raise RuntimeError('Verus archive checksum mismatch')
        tools_dir=Path(tempfile.mkdtemp(prefix='upper-verified-',dir=cache))
        with zipfile.ZipFile(archive) as z: z.extractall(tools_dir)
        for name in ('verus','rust_verify','z3'): (tools_dir/'verus-x86-linux'/name).chmod(0o755)
        verifier=str(tools_dir/'verus-x86-linux/verus'); env['VERUS_PATH']=verifier
        # Imported audit utilities use these pinned values, not PATH lookup.
        os.environ.update(VERUS_PATH=verifier,VERUS_SYSROOT=sysroot)
        import shard_host_core_proof as host
        import upper_protocol_proof as core
        host.audit_sources(); host.audit_controls(); core.audit()
        import check_sto_boundary
        check_sto_boundary.audit()
        report['source_inputs']=source_inputs()
        run('sharding-source-audit',['python3','scripts/native_sharding_proof_sources.py'])
        # The same validation routines must reject dependency and result bypasses.
        for bad in ('srpc v0.1.0 []','mtree-sys v0.1.0 []','mako-sharding v0.1.0 [engine-host,protocol]',
                    'sha2 ' + JOURNAL_HASH['sha2']):
            try: audit_tree(bad)
            except RuntimeError: pass
            else: raise RuntimeError('dependency audit control accepted forbidden implementation')
        for edge in ('', '[build-dependencies]\n'):
            users = f'mako_test_ports\n{edge}`-- mako_rocksdb\n[dev-dependencies]\n`-- mako_rocksdb'
            try: audit_tree(TEST_PORTS, port_users=users)
            except RuntimeError: pass
            else: raise RuntimeError('dependency audit accepted a non-test use of mako-test-ports')
        digest_tree = '\n'.join(name + ' ' + pin for name, pin in JOURNAL_HASH.items())
        for bad in (digest_tree.replace('v0.10.9', 'v0.10.8'), digest_tree.replace('[default,std]', '[]'),
                    digest_tree.split('\n', 1)[1]):
            try: audit_tree(bad, journal=True)
            except RuntimeError: pass
            else: raise RuntimeError('dependency audit accepted journal digest drift')
        for bad in ('', 'verification results:: 0 verified, 0 errors', 'verification results:: 22 verified, 1 errors'):
            try: validate_proof(subprocess.CompletedProcess([],0,bad))
            except RuntimeError: pass
            else: raise RuntimeError('proof result audit accepted an empty/failing run')
        for bad in ('error[E0001]\nverification results:: 0 verified, 1 errors', 'Resource limit\nverification results:: 0 verified, 1 errors'):
            try: validate_proof(subprocess.CompletedProcess([],1,bad),reject=True)
            except RuntimeError: pass
            else: raise RuntimeError('control audit accepted a nonsemantic failure')
        sto_tests = [p.stem for p in sorted((ROOT/'crates/sto-core/tests').glob('protocol_*.rs'))] + ['legacy_coordinator']
        sto_selection = ['--manifest-path','crates/Cargo.toml','-p','sto-core','--features','protocol,clock-test-hooks,test-install-observer']
        manifests=[('distributed-sto',sto_selection),('workspace',['--manifest-path','crates/Cargo.toml',*PACKAGES]),
                   ('sharding',['--manifest-path','src/cluster/Cargo.toml','--no-default-features','--features','protocol'])]
        suites = []
        for name,selection in ([] if args.extended_controls else manifests):
            report[name+'_dependencies'] = audit_dependencies(run, name, selection)
            targets = ['--lib', *[arg for target in sto_tests for arg in ('--test',target)]] if name == 'distributed-sto' else []
            artifacts=run(name+'-compile',['cargo','test','--locked',*selection,*targets,'--no-run','--message-format=json'])
            tests=[]
            for line in artifacts.stdout.splitlines():
                try: item=json.loads(line)
                except json.JSONDecodeError: continue
                if item.get('reason')!='compiler-artifact': continue
                manifest=Path(item['manifest_path'])
                import tomllib
                package=tomllib.loads(manifest.read_text())['package']['name']
                if package not in report[name+'_dependencies']: raise RuntimeError(f'forbidden compiled package: {package}')
                if package=='mako-sharding' and item['features']!=['protocol']: raise RuntimeError('native sharding feature compiled')
                if item['profile']['test'] and item.get('executable'): tests.append(item['executable'])
            if not tests: raise RuntimeError('no executable scenarios found')
            suites.append((name, tests))
        host.check_pins()
        if args.bootstrap:
            report['warmed']=True
            return

        def scenarios():
            for name, tests in suites:
                total=0
                for binary in tests:
                    result=run(name+'-'+Path(binary).name,[binary,'--test-threads=1'])
                    summaries=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;',result.stdout)
                    if not summaries or any(int(s[1]) or int(s[2]) for s in summaries): raise RuntimeError(f'{name}-{Path(binary).name}: tests skipped or failed')
                    total+=sum(int(s[0]) for s in summaries)
                if total<({'workspace':16,'sharding':26,'distributed-sto':176}[name]): raise RuntimeError(f'{name}: scenario coverage decreased')
                report[name+'_tests']=total

        def proof(name, entry, cwd=ROOT, reject=False, module=None, function=None, minimum=1, threads=1):
            command = [verifier, '--sysroot', sysroot, '--crate-type=lib', '--edition=2021',
                       '--no-cheating', '--num-threads', str(threads), '--triggers-mode', 'silent', entry]
            if module:
                command += ['--verify-only-module', module]
            if reject:
                command += ['--verify-function', function]
            result = run(name, command, cwd=cwd, expected=None)
            validate_proof(result, reject, minimum)
            print(SUMMARY.search(result.stdout)[0], flush=True)

        steps = verification_steps(workers, host, core, proof, scenarios, extended_controls=args.extended_controls)
        schedule(steps, workers, run.stop)
        if source_inputs()!=report['source_inputs']: raise RuntimeError('checked inputs changed during verification')
        if time.monotonic()-started>budget: raise TimeoutError('upper wall deadline exceeded')
        report['passed']=True
    except BaseException as error:
        report['error']=str(error)
        raise
    finally:
        report['seconds']=round(time.monotonic()-started,3)
        (output/'report.json').write_text(json.dumps(report,indent=2)+'\n')
        if tools_dir: shutil.rmtree(tools_dir)
        print(f"upper: {'PASS' if report['passed'] else 'BOOTSTRAP' if report.get('warmed') else 'FAIL'} {report['seconds']}s; {output/'report.json'}",flush=True)

if __name__=='__main__': main()
