"""Build the ICU version used for MongoDB 8.0 collation keys."""

import fcntl
import json
import os
from pathlib import Path
import subprocess

from provision import artifact


def build_icu(cache):
    spec = {
        'version': '57.1',
        'url': 'https://github.com/unicode-org/icu/releases/download/release-57-1/icu4c-57_1-src.tgz',
        'sha256': 'ff8c67cb65949b1e7808f2359f2b80f722697048e90e7cfc382ec1fe229e9581',
    }
    prefix = cache / 'icu-install'
    options = [
        f'--prefix={prefix}', '--enable-static', '--disable-shared',
        '--disable-tests', '--disable-samples', '--disable-extras',
        '--disable-icuio', '--disable-layout', '--with-data-packaging=static',
    ]
    flags = {'CFLAGS': '-O2 -fPIC', 'CXXFLAGS': '-O2 -fPIC -std=gnu++11'}
    fingerprint = json.dumps({'source': spec, 'options': options, 'flags': flags}, sort_keys=True)
    stamp = prefix / '.build-config'
    with (cache / 'icu-build.lock').open('w') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        libraries = ['libicui18n.a', 'libicuuc.a', 'libicudata.a']
        if stamp.exists() and stamp.read_text() == fingerprint and all(
                (prefix / 'lib' / lib).exists() for lib in libraries):
            return
        source = artifact(cache, 'icu', spec)
        build = cache / 'icu-build'
        build.mkdir(exist_ok=True)
        log_path = cache / 'icu-build.log'
        with log_path.open('w') as log:
            commands = [
                ['bash', str(source / 'source/configure'), *options],
                ['make', '-j', os.environ.get('CARGO_BUILD_JOBS', '8')],
                ['make', 'install'],
            ]
            for command in commands:
                try:
                    subprocess.run(command, cwd=build, env={**os.environ, **flags},
                                   stdout=log, stderr=subprocess.STDOUT, check=True)
                except subprocess.CalledProcessError:
                    log.flush()
                    print(log_path.read_text()[-4000:], flush=True)
                    raise
        stamp.write_text(fingerprint)
        print(f'Built ICU {spec["version"]} for collation. Log at {log_path}', flush=True)


if __name__ == '__main__':
    if not Path('/.dockerenv').exists() and not Path('/run/.containerenv').exists():
        raise RuntimeError('build native dependencies through scripts/mongodb_container.sh')
    build_icu(Path(os.environ['CARGO_TARGET_DIR']) / 'mongo-native')
