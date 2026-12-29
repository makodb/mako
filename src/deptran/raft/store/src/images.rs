//! Snapshot images as files.
//!
//! An image is written to `<S>-<T>.img.tmp`, synced, renamed to `<S>-<T>.img`
//! and its directory synced; only then is the record that names it queued,
//! so a crash in between leaves the previous snapshot and the longer log.
//! Each file carries a header (magic, index, term, length, CRC32C), so a
//! damaged image fails closed. A `.tmp` names no record and is deleted at
//! recovery; an image older than the one the base names is deleted at a
//! checkpoint.

use std::io;
use std::path::Path;

use crate::bytes::{put_u32, put_u64, Reader};
use crate::crash::crash_point;
use crate::crc::crc32c;
use crate::fs::StoreFs;

const MAGIC: &[u8; 8] = b"MKRFTIMG";
const HEADER: usize = 8 + 8 + 8 + 8 + 4;

pub fn name(index: u64, term: u64) -> String {
    format!("{index}-{term}.img")
}

/// The (index, term) an image name states.
pub fn parse_name(name: &str) -> Option<(u64, u64)> {
    let (s, t) = name.strip_suffix(".img")?.split_once('-')?;
    let (index, term) = (s.parse().ok()?, t.parse().ok()?);
    (self::name(index, term) == name).then_some((index, term))
}

/// Writes the image durably and returns its file name.
pub fn write(fs: &dyn StoreFs, dir: &Path, index: u64, term: u64, bytes: &[u8]) -> io::Result<String> {
    let name = name(index, term);
    let tmp = dir.join(format!("{name}.tmp"));
    if fs.exists(&tmp) {
        fs.remove_file(&tmp)?;
    }
    let mut head = Vec::with_capacity(HEADER);
    head.extend_from_slice(MAGIC);
    put_u64(&mut head, index);
    put_u64(&mut head, term);
    put_u64(&mut head, bytes.len() as u64);
    put_u32(&mut head, crc32c(bytes));
    let mut f = fs.create_new(&tmp)?;
    f.write_all(&head)?;
    f.write_all(bytes)?;
    f.sync_data()?;
    crash_point("image.synced");
    drop(f);
    // rename replaces an existing image of the same name atomically.
    fs.rename(&tmp, &dir.join(&name))?;
    crash_point("image.rename");
    fs.sync_dir(dir)?;
    crash_point("image.dirsync");
    Ok(name)
}

/// Reads and checks an image: its bytes, or why it is not the named one.
pub fn read(fs: &dyn StoreFs, dir: &Path, name: &str) -> Result<Vec<u8>, String> {
    read_checked(fs, dir, name).map_err(|e| e.to_string())
}

/// Preserve filesystem failures separately from permanent format errors.
pub fn read_checked(fs: &dyn StoreFs, dir: &Path, name: &str) -> io::Result<Vec<u8>> {
    let invalid = |s: String| io::Error::new(io::ErrorKind::InvalidData, s);
    let (index, term) =
        parse_name(name).ok_or_else(|| invalid(format!("{name}: not an image name")))?;
    let path = dir.join(name);
    let mut b = fs.read(&path)?;
    if b.len() < HEADER || &b[..8] != MAGIC {
        return Err(invalid(format!("{}: not an image", path.display())));
    }
    let mut r = Reader::new(&b[8..HEADER]);
    let (i, t, len, crc) = (
        r.u64().map_err(invalid)?,
        r.u64().map_err(invalid)?,
        r.u64().map_err(invalid)?,
        r.u32().map_err(invalid)?,
    );
    let body = &b[HEADER..];
    if (i, t) != (index, term) || body.len() as u64 != len || crc32c(body) != crc {
        return Err(invalid(format!("{}: damaged image", path.display())));
    }
    b.drain(..HEADER);
    Ok(b)
}

/// Deletes every image below `keep_index` (a checkpoint: an image above
/// the snapshot may be one whose record is still on its way).
pub fn cleanup(fs: &dyn StoreFs, dir: &Path, keep_index: u64) -> io::Result<usize> {
    remove_where(fs, dir, |f| parse_name(f).is_some_and(|(s, _)| s < keep_index))
}

/// Recovery's cleanup: deletes image temporaries and every image but `keep`, the
/// one the recovered state names. Nothing is in flight at recovery, so an
/// image no record names -- written and synced, but its record never reached
/// the WAL -- is an orphan, and would otherwise outlive every later
/// checkpoint until a later snapshot passed it.
pub fn cleanup_unnamed(fs: &dyn StoreFs, dir: &Path, keep: Option<&str>) -> io::Result<usize> {
    remove_where(fs, dir, |f| {
        Some(f) != keep && parse_name(f.strip_suffix(".tmp").unwrap_or(f)).is_some()
    })
}

fn remove_where(fs: &dyn StoreFs, dir: &Path, doomed: impl Fn(&str) -> bool) -> io::Result<usize> {
    let mut n = 0;
    for f in fs.list(dir)? {
        if doomed(&f) {
            crash_point("image.delete");
            fs.remove_file(&dir.join(&f))?;
            n += 1;
        }
    }
    if n > 0 {
        fs.sync_dir(dir)?;
    }
    Ok(n)
}
