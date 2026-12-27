#!/usr/bin/env python3
"""Build the pinned PCRE2 engine with MongoDB 8.0's matching limits."""
import fcntl
import json
import os
from pathlib import Path
import subprocess

from provision import artifact


def main():
    if not Path('/.dockerenv').exists() and not Path('/run/.containerenv').exists():
        raise RuntimeError('build native dependencies through scripts/mongodb_container.sh')
    cache = Path(os.environ['CARGO_TARGET_DIR']) / 'mongo-native'
    cache.mkdir(parents=True, exist_ok=True)
    spec = {
        'version': '10.40',
        'url': 'https://github.com/PCRE2Project/pcre2/releases/download/pcre2-10.40/pcre2-10.40.tar.bz2',
        'sha256': '14e4b83c4783933dc17e964318e6324f7cae1bc75d8f3c79bc6969f00c159d68',
    }
    prefix = cache / 'pcre2-install'
    options = {
        'CMAKE_POLICY_VERSION_MINIMUM': '3.5',
        'CMAKE_BUILD_TYPE': 'Release', 'CMAKE_INSTALL_PREFIX': str(prefix),
        'CMAKE_INSTALL_LIBDIR': 'lib', 'BUILD_SHARED_LIBS': 'OFF',
        'PCRE2_BUILD_TESTS': 'OFF', 'PCRE2_BUILD_PCRE2GREP': 'OFF',
        'PCRE2_BUILD_PCRE2_8': 'ON', 'PCRE2_BUILD_PCRE2_16': 'OFF', 'PCRE2_BUILD_PCRE2_32': 'OFF',
        'PCRE2_SUPPORT_UNICODE': 'ON', 'PCRE2_SUPPORT_JIT': 'OFF',
        'PCRE2_MATCH_LIMIT': '200000', 'PCRE2_MATCH_LIMIT_DEPTH': '4000',
        'PCRE2_PARENS_NEST_LIMIT': '250', 'PCRE2_LINK_SIZE': '2', 'PCRE2_HEAP_LIMIT': '20000000',
    }
    fingerprint = json.dumps({'source': spec, 'options': options}, sort_keys=True)
    stamp = prefix / '.build-config'
    with (cache / 'build.lock').open('w') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if stamp.exists() and stamp.read_text() == fingerprint and (prefix / 'lib/libpcre2-8.a').exists():
            return
        source = artifact(cache, 'pcre2', spec)
        build = cache / 'pcre2-build'
        log_path = cache / 'pcre2-build.log'
        with log_path.open('w') as log:
            commands = [
                ['cmake', '-S', str(source), '-B', str(build)] + [f'-D{name}={value}' for name, value in options.items()],
                ['cmake', '--build', str(build), '--parallel', os.environ.get('CARGO_BUILD_JOBS', '8')],
                ['cmake', '--install', str(build)],
            ]
            for command in commands:
                try:
                    subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
                except subprocess.CalledProcessError:
                    log.flush()
                    print(log_path.read_text()[-8000:], flush=True)
                    raise
        stamp.write_text(fingerprint)
        print(f'Built PCRE2 {spec["version"]}; build log: {log_path}', flush=True)


if __name__ == '__main__':
    main()
