//! Independent upstream RocksDB fixture for the Mako row format.
use rocksdb::{DBWithThreadMode, Options, ReadOptions, SingleThreaded};
use std::path::Path;

type Raw = DBWithThreadMode<SingleThreaded>;

fn split(key: &[u8]) -> (&[u8], &[u8]) {
    key.split_at(key.len().saturating_sub(16))
}
pub(super) fn options() -> Options {
    let mut options = Options::default();
    options.set_comparator_with_ts(
        "mako.Hlc128BE.v1",
        16,
        Box::new(|a, b| {
            let (a, first) = split(a);
            let (b, second) = split(b);
            a.cmp(b).then(second.cmp(first))
        }),
        Box::new(<[u8]>::cmp),
        Box::new(|a, first, b, second| {
            let a = if first { split(a).0 } else { a };
            let b = if second { split(b).0 } else { b };
            a.cmp(b)
        }),
    );
    options
}

pub fn create(path: &Path, families: &[&str]) -> Raw {
    let mut opts = Options::default();
    opts.create_if_missing(true);
    opts.create_missing_column_families(true);
    Raw::open_cf_with_opts(&opts, path, families.iter().map(|&name| (name, options()))).unwrap()
}
pub fn seed(db: &Raw, family: &str, key: &[u8], value: &[u8]) {
    let mut bytes = vec![0; 20];
    bytes.extend_from_slice(&1u64.to_be_bytes());
    bytes.push(1);
    bytes.extend_from_slice(value);
    db.put_cf_with_ts(db.cf_handle(family).unwrap(), key, [0; 16], bytes)
        .unwrap();
}
pub fn reopen(path: &Path, read_only: bool) -> Raw {
    let opts = Options::default();
    let families = Raw::list_cf(&opts, path).unwrap().into_iter().map(|name| {
        let family = if name == "__mako_internal_v2" {
            Options::default()
        } else {
            options()
        };
        (name, family)
    });
    if read_only {
        Raw::open_cf_with_opts_for_read_only(&opts, path, families, false).unwrap()
    } else {
        Raw::open_cf_with_opts(&opts, path, families).unwrap()
    }
}
pub fn latest() -> ReadOptions {
    let mut options = ReadOptions::default();
    options.set_timestamp([255; 16]);
    options
}
pub fn get(db: &Raw, family: &str, key: &[u8]) -> Option<Vec<u8>> {
    let bytes = db
        .get_cf_opt(db.cf_handle(family).unwrap(), key, &latest())
        .unwrap()?;
    assert!(bytes.len() >= 29);
    assert_ne!(&bytes[20..28], &[0; 8]);
    match bytes[28] {
        0 if bytes.len() == 29 => None,
        1 => Some(bytes[29..].to_vec()),
        _ => panic!("invalid native version"),
    }
}
