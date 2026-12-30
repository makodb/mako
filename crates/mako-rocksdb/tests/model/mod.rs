//! Shared fixture for the four model tests. Replay with MAKO_MODEL_SEED=<u64>.
//! MAKO_MODEL_SCALE=N multiplies the workload and its 20-second time budget.
use std::{
    collections::BTreeMap,
    env, fs,
    path::Path,
    process::{self, Command},
    thread,
    time::{Duration, Instant, SystemTime},
};

pub type Rows = BTreeMap<Vec<u8>, Vec<u8>>;

// A plain collect into a map would silently lose duplicates and order errors.
pub fn scan(iter: mako_rocksdb::DBIterator<'_>) -> Rows {
    let mut rows = Rows::new();
    for pair in iter {
        let (key, value) = pair.unwrap();
        if let Some((prev, _)) = rows.last_key_value() {
            assert!(
                prev.as_slice() < &*key,
                "unexpected scan order {prev:?}, {key:?}"
            );
        }
        rows.insert(key.into_vec(), value.into_vec());
    }
    rows
}

pub struct Rng(u64);

impl Rng {
    // SplitMix64. Zero is also a valid seed.
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }

    pub fn pick(&mut self, count: usize) -> usize {
        self.next() as usize % count
    }
}

pub fn budget(scale: usize) -> Duration {
    Duration::from_secs(20 * scale as u64)
}

pub fn run(name: &str, test: impl FnOnce(&Path, &mut Rng, usize)) {
    let seed = env::var("MAKO_MODEL_SEED").map_or(0x5eed, |s| s.parse().unwrap());
    let scale = env::var("MAKO_MODEL_SCALE").map_or(1, |s| s.parse().unwrap());
    assert!(scale > 0);
    if let Some(dir) = env::var_os("MAKO_MODEL_WORKER") {
        let root = Path::new(&dir);
        test(root, &mut Rng(seed), scale);
        fs::write(root.join("passed"), []).unwrap();
        return;
    }

    // Bound even blocking opens, native teardown and elections. The parent owns
    // the directory so it can clean up after a panic or a killed worker too.
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = env::temp_dir().join(format!("mako-{name}-{}-{seed}-{nonce}", process::id()));
    fs::create_dir(&root).unwrap();
    eprintln!("{name} MAKO_MODEL_SEED={seed} MAKO_MODEL_SCALE={scale}");
    let start = Instant::now();
    let mut worker = Command::new(env::current_exe().unwrap())
        .args(["--nocapture", "--quiet"])
        .env("MAKO_MODEL_WORKER", &root)
        .spawn()
        .unwrap();
    let status = loop {
        if let Some(status) = worker.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() >= budget(scale) {
            worker.kill().unwrap();
            worker.wait().unwrap();
            break None;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let passed = root.join("passed").exists();
    fs::remove_dir_all(root).unwrap();
    let status = status.expect("model test exceeded its time budget");
    assert!(status.success() && passed, "{name} seed {seed}: {status}");
}
