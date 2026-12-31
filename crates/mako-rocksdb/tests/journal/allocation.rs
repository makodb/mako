//! Exercise the same database options on creation, WAL recovery and SST writes.
use super::{data, log, Directory, Options, DB};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
};

fn check_options(dir: &Path) {
    // FIEMAP can hide the unused part of an extent after truncation.
    // Check the options RocksDB actually persisted on each open as well.
    let mut found = false;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .unwrap()
            .as_encoded_bytes()
            .starts_with(b"OPTIONS-")
        {
            let text = fs::read_to_string(&path).unwrap();
            let value = text
                .lines()
                .find_map(|line| line.trim().strip_prefix("allow_fallocate="));
            assert_eq!(value, Some("false"), "allow_fallocate in {path:?}");
            found = true;
        }
    }
    assert!(found, "missing RocksDB OPTIONS in {dir:?}");
}

// linux/fiemap.h. With extent_count = 0 the kernel returns just the
// number of mapped extents in the requested range, including unwritten ones.
#[repr(C)]
struct Fiemap {
    start: u64,
    length: u64,
    flags: u32,
    mapped_extents: u32,
    extent_count: u32,
    reserved: u32,
}

fn check_extents(dir: &Path, extension: &str) {
    let mut written = false;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != extension) {
            continue;
        }
        let file = File::open(&path).unwrap();
        let meta = file.metadata().unwrap();
        let end = meta.len().next_multiple_of(meta.blksize());
        let mut map = Fiemap {
            start: end,
            length: u64::MAX,
            flags: 1, // FIEMAP_FLAG_SYNC
            mapped_extents: 0,
            extent_count: 0,
            reserved: 0,
        };
        // FS_IOC_FIEMAP from linux/fs.h.
        let request = libc::_IOWR::<Fiemap>(b'f'.into(), 11);
        // SAFETY: the open fd and writable header live through ioctl. No
        // variable-length array follows the header in a count-only query.
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), request, &mut map) };
        assert_eq!(rc, 0, "{path:?}: {}", io::Error::last_os_error());
        // Sample charged blocks after FIEMAP_FLAG_SYNC has flushed the file.
        let allocated = file.metadata().unwrap().blocks() * 512;
        eprintln!(
            "{path:?}: {} bytes, {allocated} allocated, {} extents past EOF",
            meta.len(),
            map.mapped_extents
        );
        assert_eq!(map.mapped_extents, 0, "{path:?} reserved space past {end}");
        assert!(
            allocated <= end,
            "{path:?} holds {allocated} bytes for {}",
            meta.len()
        );
        written |= meta.len() > 0;
    }
    assert!(written, "missing nonempty .{extension} in {dir:?}");
}

#[test]
fn small_ssts_and_wals_do_not_reserve_space_on_btrfs() {
    let tmp = File::open(std::env::temp_dir()).unwrap();
    let mut stat = std::mem::MaybeUninit::uninit();
    // SAFETY: fstatfs initializes the result on success, checked before use.
    let rc = unsafe { libc::fstatfs(tmp.as_raw_fd(), stat.as_mut_ptr()) };
    assert_eq!(rc, 0, "{}", io::Error::last_os_error());
    let kind = unsafe { stat.assume_init() }.f_type;
    let btrfs = kind == libc::BTRFS_SUPER_MAGIC;
    if !btrfs {
        writeln!(
            io::stderr(),
            "SKIP btrfs FIEMAP checks on filesystem {kind:#x}. Checking RocksDB OPTIONS only."
        )
        .unwrap();
    }

    let mut options = Options::default();
    options.create_if_missing(true);
    let rounds = if btrfs { 8 } else { 1 };
    for _ in 0..rounds {
        let root = Directory::new();
        let dirs = [data(&root.0), log(&root.0).join("base")];
        let open = || DB::open_cf(&options, &dirs[0], ["default", "other"]).unwrap();
        let db = open();
        db.put(b"k", b"first").unwrap();
        db.put_cf(db.cf_handle("other").unwrap(), b"k", b"second")
            .unwrap();
        // Ordinary embedded batches leave only the journal WAL. Keep the
        // live and closed WAL allocation checks for both policies.
        let no_row_wal = || {
            assert!(fs::read_dir(&dirs[0])
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "log"))
                .all(|p| p.metadata().unwrap().len() == 0));
        };
        no_row_wal();
        if btrfs {
            check_extents(&dirs[1], "log");
        }
        drop(db);
        no_row_wal();
        for dir in &dirs {
            check_options(dir);
        }
        if btrfs {
            check_extents(&dirs[1], "log");
        }

        // Generate a real row WAL using the synchronous server path.
        let mut cfg = super::config(&root.0);
        let mut other = cfg.tables[0].clone();
        other.id = 2;
        other.name = "other".into();
        cfg.tables.push(other);
        let db = super::synchronous_rows(cfg, &[(b"server", b"wal")]);
        if btrfs {
            // A live WAL still exposes the reservation that close truncates.
            for dir in &dirs {
                check_extents(dir, "log");
            }
        }
        drop(db);
        for dir in &dirs {
            check_options(dir);
            if btrfs {
                check_extents(dir, "log");
            }
        }
        // Recover the small WALs into SSTs in both databases.
        let db = open();
        assert_eq!(db.get(b"k").unwrap().unwrap(), b"first");
        assert_eq!(db.get(b"server").unwrap().unwrap(), b"wal");
        assert_eq!(
            db.get_cf(db.cf_handle("other").unwrap(), b"k")
                .unwrap()
                .unwrap(),
            b"second"
        );
        drop(db);
        for dir in &dirs {
            check_options(dir);
            if btrfs {
                check_extents(dir, "sst");
            }
        }
    }
}
