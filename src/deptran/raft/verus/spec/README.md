# Pinned Raft specification

`base-1bb2f142.tar.gz` contains the 43 files needed to reconstruct the pure Raft
proof dependency from upstream commit
`1bb2f1429b41102cd5ff28973c949fca9dc825bb`. It includes the upstream MIT license.
`BASE_SOURCES.json` records provenance, archive SHA-256, selected Git paths and
every unpatched file's SHA-256. The archive is source, never a trusted verifier
export. It avoids requiring access credentials for the upstream repository in CI.

The gate applies all five patches in `SPEC_VERSION.toml`, checks the 18 resulting
file pins, and verifies the 617-obligation pure specification with `--no-cheating`
before importing a newly generated export. It uses the fixed full base commit,
not the unavailable historical export tag. An optional `--spec-repo PATH` reads
that same commit from immutable Git objects and checks the same baseline hashes.

To reproduce the archive, run `git archive --format=tar BASE PATH...` in the
upstream repository, using `base_commit` and `paths` from `BASE_SOURCES.json`, then
compress those exact tar bytes with Python `gzip.compress(data, mtime=0)`.
Updating the dependency requires reviewing both manifests, the archive pin in
`scripts/raft_membership_proof.py`, the patch series and all proof results.

Inside the build container:

```sh
python3 scripts/raft_membership_proof.py --bootstrap
python3 scripts/raft_membership_proof.py --cpus 32 --timeout 600
```

The bootstrap downloads only the digest-pinned verifier. The separate timed gate
always reconstructs and verifies its imports. No RocksDB, Masstree or RPC build is
needed. Reports and full source fingerprints are under
`BUILD_DIR/raft-membership/runs/`.
