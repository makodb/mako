//! Incremental BLOB I/O, backup and SQLite database images.
//!
//! Observable state transitions for one selected handle and schema. See
//! transfer.md for projections to C arguments, failure inputs and evidence.
use vstd::prelude::*;

verus! {

pub type Bytes = Seq<u8>;
pub enum Code {
    Ok, Done, Error, Abort, ReadOnly, Busy, Locked, NoMem, IoErr, Full,
}

pub open spec fn failure(rc: Code) -> bool {
    rc != Code::Ok && rc != Code::Done
}

// Table identity includes schema and connection. The lookup and its
// eligibility flags come from one transaction. Text is raw bytes too.
pub struct Target {
    pub table: nat,
    pub column: nat,
    pub row: i64,
}

pub struct Lookup {
    pub target: Target,
    pub exists: bool, // includes table and column resolution
    pub without_rowid: bool,
    pub blob_or_text: bool,
    pub indexed_or_unique: bool,
    pub enforced_child_key: bool,
    pub data: Bytes,
}

pub open spec fn eligible(r: Lookup, write: bool) -> bool {
    &&& r.exists && !r.without_rowid && r.blob_or_text
    &&& !write || !(r.indexed_or_unique || r.enforced_child_key)
}

pub enum Phase { Live, Expired, Aborted, WriterRevoked, Closed }

pub struct Blob {
    pub target: Target,
    pub write: bool,
    pub data: Bytes,
    pub phase: Phase,
}

pub open spec fn opened(r: Lookup, write: bool) -> Blob {
    Blob { target: r.target, write, data: r.data, phase: Phase::Live }
}

pub open spec fn sqlite3_blob_open(
    r: Lookup, write: bool, storage: Code, handle: Option<Blob>, rc: Code,
) -> bool {
    &&& storage != Code::Done
    &&& rc == (if storage != Code::Ok { storage }
        else if eligible(r, write) { Code::Ok } else { Code::Error })
    &&& handle == (if rc == Code::Ok { Some(opened(r, write)) } else { None })
}

// A write to any column of this row, including an identical SQL UPDATE,
// invalidates the pin. The aborted phase records a detected invalidation.
pub open spec fn row_change(b: Blob, t: Target) -> Blob {
    if b.phase == Phase::Live && b.target.table == t.table && b.target.row == t.row {
        Blob { phase: Phase::Expired, ..b }
    } else { b }
}

pub open spec fn rollback(b: Blob) -> Blob {
    if b.write && (b.phase == Phase::Live || b.phase == Phase::Expired) {
        Blob { phase: Phase::WriterRevoked, ..b }
    } else { b }
}

pub open spec fn aborted(b: Blob) -> Blob {
    if b.phase == Phase::WriterRevoked { b } else { Blob { phase: Phase::Aborted, ..b } }
}

pub open spec fn sqlite3_blob_reopen(
    b: Blob, r: Lookup, storage: Code, post: Blob, rc: Code,
) -> bool {
    &&& b.phase != Phase::Closed
    &&& r.target.table == b.target.table && r.target.column == b.target.column
    &&& storage != Code::Done
    &&& rc == (if b.phase != Phase::Live { Code::Abort }
        else if storage != Code::Ok { storage }
        else if eligible(r, b.write) { Code::Ok } else { Code::Error })
    &&& post == (if rc == Code::Ok { opened(r, b.write) } else { aborted(b) })
}

pub open spec fn sqlite3_blob_bytes(b: Blob, size: nat) -> bool {
    b.phase != Phase::Closed && size == (if b.phase == Phase::Aborted { 0 } else { b.data.len() })
}

// Add in mathematical integers, independent of the width of a C int.
pub open spec fn in_bounds(b: Blob, offset: i32, n: i32) -> bool {
    0 <= offset && 0 <= n && offset + n <= b.data.len()
}

pub open spec fn access(b: Blob, offset: i32, n: i32, writing: bool, storage: Code) -> Code {
    if !in_bounds(b, offset, n) { Code::Error }
    else if b.phase == Phase::Aborted || b.phase == Phase::WriterRevoked { Code::Abort }
    else if writing && !b.write { Code::ReadOnly }
    else if b.phase == Phase::Expired { Code::Abort }
    else { storage }
}

pub open spec fn sqlite3_blob_read(
    b: Blob, offset: i32, n: i32, buf: Bytes, storage: Code,
    post: Blob, out: Bytes, rc: Code,
) -> bool {
    &&& b.phase != Phase::Closed && n <= buf.len() && storage != Code::Done
    &&& rc == access(b, offset, n, false, storage)
    &&& post == (if rc == Code::Abort { aborted(b) } else { b })
    &&& out == (if rc == Code::Ok {
        b.data.subrange(offset as int, offset + n) + buf.skip(n as int)
    } else { buf })
}

pub open spec fn sqlite3_blob_write(
    b: Blob, offset: i32, n: i32, buf: Bytes, storage: Code, post: Blob, rc: Code,
) -> bool {
    &&& b.phase != Phase::Closed && n <= buf.len() && storage != Code::Done
    &&& rc == access(b, offset, n, true, storage)
    &&& post == (if rc == Code::Ok {
        Blob { data: b.data.take(offset as int) + buf.take(n as int) + b.data.skip(offset + n), ..b }
    } else if rc == Code::Abort { aborted(b) } else { b })
}

pub enum Completion { Deferred, Committed, RolledBack(Code), Unknown(nat) }

// owns_writer includes transaction identity. A pin revoked by ROLLBACK
// cannot complete a transaction started after that rollback.
pub open spec fn sqlite3_blob_close(
    handle: Option<Blob>, owns_writer: bool, last: bool, autocommit: bool,
    outcome: Completion, post: Option<Blob>, rc: Code,
) -> bool {
    match handle {
        None => post.is_none() && outcome == Completion::Deferred && rc == Code::Ok,
        Some(b) => {
            let revoked = b.phase == Phase::WriterRevoked;
            let commit = owns_writer && last && autocommit;
            &&& (revoked || b.phase == Phase::Aborted) ==> !owns_writer
            &&& b.phase != Phase::Closed
            &&& post == Some(Blob { phase: Phase::Closed, ..b })
            &&& match outcome {
                Completion::Deferred => !commit && rc == (if revoked { Code::Abort } else { Code::Ok }),
                Completion::Committed => commit && rc == Code::Ok,
                Completion::RolledBack(e) => commit && failure(e) && rc == e,
                Completion::Unknown(_) => commit && rc == Code::IoErr,
            }
        },
    }
}

pub proof fn open_pin_is_exact(r: Lookup, w: bool, b: Blob)
    requires sqlite3_blob_open(r, w, Code::Ok, Some(b), Code::Ok)
    ensures eligible(r, w), sqlite3_blob_bytes(b, r.data.len()), b.write == w, b.target == r.target
{}

pub proof fn row_expiry_blocks_access(b: Blob, t: Target, buf: Bytes, out: Bytes, post: Blob, rc: Code)
    requires
        b.phase == Phase::Live, t.table == b.target.table, t.row == b.target.row,
        sqlite3_blob_read(row_change(b, t), 0, 0, buf, Code::Ok, post, out, rc),
    ensures rc == Code::Abort, buf == out, sqlite3_blob_bytes(post, 0), post.data == b.data
{}

pub proof fn reopen_preserves_rights_or_revokes_pin(
    b: Blob, r: Lookup, storage: Code, post: Blob, rc: Code,
)
    requires sqlite3_blob_reopen(b, r, storage, post, rc)
    ensures
        post.target.table == b.target.table, post.target.column == b.target.column,
        post.write == b.write,
        rc == Code::Ok ==> post.target.row == r.target.row && post.data == r.data,
        rc != Code::Ok ==> (post.phase == Phase::Aborted || post.phase == Phase::WriterRevoked)
            && post.data == b.data,
        b.phase == Phase::Aborted ==> rc == Code::Abort,
{}

pub proof fn write_frames_untouched_bytes(
    b: Blob, off: i32, n: i32, src: Bytes, storage: Code, post: Blob, rc: Code,
)
    requires sqlite3_blob_write(b, off, n, src, storage, post, rc)
    ensures
        post.data.len() == b.data.len(),
        rc != Code::Ok ==> post.data == b.data,
        rc == Code::Ok ==> b.write && in_bounds(b, off, n),
        forall |i:int| 0 <= i < b.data.len() && (i < off || i >= off + n)
            ==> #[trigger] post.data[i] == b.data[i],
{
    if rc == Code::Ok {
        let head = b.data.take(off as int) + src.take(n as int);
        assert(head.len() == off + n);
        assert forall |i:int| 0 <= i < b.data.len() && (i < off || i >= off + n)
            implies #[trigger] post.data[i] == b.data[i] by {
            if i < off { assert(head[i] == b.data[i]); }
            else { assert(b.data.skip(off + n)[i - head.len()] == b.data[i]); }
        }
    }
}

pub proof fn read_your_write(
    b: Blob, off: i32, n: i32, src: Bytes, post: Blob, buf: Bytes, out: Bytes,
)
    requires
        sqlite3_blob_write(b, off, n, src, Code::Ok, post, Code::Ok),
        sqlite3_blob_read(post, off, n, buf, Code::Ok, post, out, Code::Ok),
    ensures
        out.len() == buf.len(), out.take(n as int) == src.take(n as int),
        out.skip(n as int) == buf.skip(n as int),
{
    let head = b.data.take(off as int) + src.take(n as int);
    assert(head.len() == off + n);
    assert forall |i:int| 0 <= i < n implies #[trigger] post.data[off + i] == src[i] by {
        assert(head[off + i] == src.take(n as int)[i]);
    }
    assert(post.data.subrange(off as int, off + n) =~= src.take(n as int));
    assert(out.take(n as int) =~= src.take(n as int));
    assert(out.skip(n as int) =~= buf.skip(n as int));
}

pub proof fn rollback_revokes_writer_without_losing_length(b: Blob, src: Bytes)
    requires b.phase == Phase::Live
    ensures
        !b.write ==> rollback(b) == b,
        b.write ==> sqlite3_blob_bytes(rollback(b), b.data.len()),
        b.write ==> sqlite3_blob_write(rollback(b), 0, 0, src, Code::Ok, rollback(b), Code::Abort),
        b.write ==> sqlite3_blob_close(Some(rollback(b)), false, true, true, Completion::Deferred,
            Some(Blob { phase: Phase::Closed, ..b }), Code::Abort),
{}

pub proof fn close_is_terminal_even_on_error(
    b: Blob, owns: bool, last: bool, auto: bool, outcome: Completion, post: Blob, rc: Code,
)
    requires sqlite3_blob_close(Some(b), owns, last, auto, outcome, Some(post), rc)
    ensures
        post.phase == Phase::Closed,
        !owns ==> outcome == Completion::Deferred,
        forall |size:nat| !(#[trigger] sqlite3_blob_bytes(post, size)),
{}

pub proof fn example_edit_second_byte(t: Target)
    ensures
        exists |b: Blob, post: Blob|
            b.target == t && b.data == seq![65u8, 66, 67] && post.data == seq![65u8, 0, 67]
            && #[trigger] sqlite3_blob_write(b, 1, 1, seq![0u8], Code::Ok, post, Code::Ok)
            && sqlite3_blob_read(post, 1, 1, seq![99u8, 98], Code::Ok, post, seq![0u8, 98], Code::Ok),
{
    let b = Blob { target: t, write: true, data: seq![65u8, 66, 67], phase: Phase::Live };
    let post = Blob { data: seq![65u8, 0, 67], ..b };
    assert(b.data.take(1) + seq![0u8].take(1) + b.data.skip(2) =~= post.data);
    assert(post.data.subrange(1, 2) + seq![99u8, 98].skip(1) =~= seq![0u8, 98]);
    assert(sqlite3_blob_write(b, 1, 1, seq![0u8], Code::Ok, post, Code::Ok));
}

// Backup counts logical page units. The byte sequences identify their
// contents in a single view. Physical root remapping is outside this model.
pub type Pages = Seq<Bytes>;

pub struct Backup {
    pub live: bool, // reserves the destination, retains the source
    pub original: Pages,
    pub dest: Option<Pages>, // None iff the durable decision is unknown
    pub source: Pages,
    pub staged: Pages,
    pub last: Code,
    pub uncertain: Option<nat>, // retained Mako transaction identity
}

pub open spec fn backup_ok(b: Backup) -> bool {
    &&& b.live
    &&& b.staged.len() <= b.source.len()
    &&& b.staged == b.source.take(b.staged.len() as int)
    &&& b.uncertain.is_some() ==> b.last == Code::IoErr
    &&& b.last == Code::Done || b.uncertain.is_some() ==> b.staged == b.source
    &&& b.dest == (if b.uncertain.is_some() { None }
        else if b.last == Code::Done { Some(b.source) } else { Some(b.original) })
}

pub open spec fn initial(dest: Pages) -> Backup {
    Backup {
        live: true, original: dest, dest: Some(dest),
        source: Seq::empty(), staged: Seq::empty(), last: Code::Ok, uncertain: None,
    }
}

// in_use refers to an actual read/write transaction on this catalog.
// A deferred BEGIN with no access does not count.
pub open spec fn sqlite3_backup_init(
    src_id: nat, dest_id: nat, names_resolve: bool, in_use: bool, dest: Pages,
    oom: bool, prior_diagnostic: Code, handle: Option<Backup>, diagnostic: Code,
) -> bool {
    let invalid = src_id == dest_id || !names_resolve || in_use;
    &&& handle == (if invalid || oom { None } else { Some(initial(dest)) })
    &&& diagnostic == (if invalid { Code::Error }
        else if oom { Code::NoMem } else { prior_diagnostic })
}

pub open spec fn sqlite3_backup_remaining(b: Backup, n: nat) -> bool {
    backup_ok(b) && n + b.staged.len() == b.source.len()
}

pub open spec fn sqlite3_backup_pagecount(b: Backup, n: nat) -> bool {
    backup_ok(b) && n == b.source.len()
}

pub enum Change {
    Retained, // same view or a retained reader
    Local,    // certified source-connection changes only
    External, // invalidated view, including mixed local and external changes
}

pub enum Step {
    Advance,
    Failure(Code),
    LostCommit(nat),
}

pub open spec fn may_step(b: Backup) -> bool {
    b.last == Code::Ok || b.last == Code::Busy || b.last == Code::Locked
}

pub open spec fn base(b: Backup, src: Pages, change: Change) -> nat {
    if change == Change::External { 0 }
    else if b.staged.len() > src.len() { src.len() }
    else { b.staged.len() }
}

pub open spec fn progress(b: Backup, n: i32, src: Pages, change: Change) -> nat {
    let k = base(b, src, change);
    if n < 0 || k + n >= src.len() { src.len() } else { (k + n) as nat }
}

pub open spec fn sqlite3_backup_step(
    b: Backup, n: i32, src: Pages, change: Change, event: Step, post: Backup, rc: Code,
) -> bool {
    let k = progress(b, n, src, change);
    &&& backup_ok(b)
    &&& rc == post.last
    &&& if !may_step(b) {
        post == b
    } else {
        &&& change == Change::Retained ==> src == b.source
        &&& match event {
            Step::Failure(e) => failure(e) && post == (Backup { last: e, ..b }),
            Step::LostCommit(id) => k == src.len() && post == (Backup {
                source: src, staged: src, dest: None,
                last: Code::IoErr, uncertain: Some(id), ..b
            }),
            Step::Advance => post == (Backup {
                source: src, staged: src.take(k as int),
                dest: if k == src.len() { Some(src) } else { Some(b.original) },
                last: if k == src.len() { Code::Done } else { Code::Ok }, ..b
            }),
        }
    }
}

// A successful step need not be the last one. Immediate finish after
// BUSY/LOCKED reports the retained status in the pinned implementation.
pub open spec fn sqlite3_backup_finish(
    handle: Option<Backup>, post: Option<Backup>, rc: Code,
) -> bool {
    match handle {
        None => post.is_none() && rc == Code::Ok,
        Some(b) => {
            &&& backup_ok(b)
            &&& post == Some(Backup { live: false, staged: Seq::empty(), ..b })
            &&& rc == (if b.last == Code::Done { Code::Ok } else { b.last })
        },
    }
}

pub proof fn init_has_no_progress(dest: Pages, previous: Code)
    ensures
        sqlite3_backup_init(1, 2, true, false, dest, false, previous, Some(initial(dest)), previous),
        sqlite3_backup_remaining(initial(dest), 0), sqlite3_backup_pagecount(initial(dest), 0),
{
    assert(Seq::<Bytes>::empty().take(0) =~= Seq::<Bytes>::empty());
}

pub proof fn step_never_publishes_a_prefix(
    b: Backup, n: i32, src: Pages, change: Change, e: Step, post: Backup, rc: Code,
)
    requires sqlite3_backup_step(b, n, src, change, e, post, rc)
    ensures
        backup_ok(post),
        post.original == b.original,
        post.dest.is_some() ==> post.dest == Some(b.original)
            || (rc == Code::Done && post.dest == Some(post.source)),
        !may_step(b) ==> post == b,
        b.uncertain.is_some() ==> post.uncertain == b.uncertain && rc == Code::IoErr,
{
    let k = progress(b, n, src, change);
    assert(0 <= k <= src.len());
    assert(src.take(src.len() as int) =~= src);
}

pub proof fn bounded_step_refreshes_earlier_pages(
    b: Backup, n: i32, src: Pages, change: Change, post: Backup, rc: Code,
)
    requires may_step(b), sqlite3_backup_step(b, n, src, change, Step::Advance, post, rc)
    ensures
        sqlite3_backup_pagecount(post, src.len()),
        post.staged == src.take(post.staged.len() as int),
        n < 0 ==> post.dest == Some(src) && rc == Code::Done,
        n >= 0 ==> base(b, src, change) <= post.staged.len() <= base(b, src, change) + n,
        change == Change::External && n == 0 ==> post.staged.len() == 0,
        rc == Code::Done <==> sqlite3_backup_remaining(post, 0),
{
    step_never_publishes_a_prefix(b, n, src, change, Step::Advance, post, rc);
}

pub proof fn finish_releases_destination_without_replay(b: Backup, post: Backup, rc: Code)
    requires sqlite3_backup_finish(Some(b), Some(post), rc)
    ensures
        !post.live, post.staged.len() == 0, post.uncertain == b.uncertain,
        post.dest == b.dest, b.uncertain.is_some() ==> rc == Code::IoErr,
        b.last != Code::Done && b.uncertain.is_none() ==> post.dest == Some(b.original),
{}

pub proof fn example_retry_after_busy(dest: Pages, src: Pages)
    ensures
        exists |busy: Backup, done: Backup|
            sqlite3_backup_step(initial(dest), (-1) as i32, src, Change::External,
                Step::Failure(Code::Busy), busy, Code::Busy)
            && #[trigger] sqlite3_backup_step(busy, (-1) as i32, src, Change::External,
                Step::Advance, done, Code::Done)
            && done.dest == Some(src),
{
    init_has_no_progress(dest, Code::Ok);
    let busy = Backup { last: Code::Busy, ..initial(dest) };
    let done = Backup { dest: Some(src), source: src, staged: src, last: Code::Done, ..busy };
    assert(src.take(src.len() as int) =~= src);
    assert(sqlite3_backup_step(busy, (-1) as i32, src, Change::External, Step::Advance, done, Code::Done));
}

// A serialized view may be generated from logical Mako records or backed
// by a contiguous buffer installed by deserialize. Shared is the original
// persistent image as seen by peers, never replaced by a private mount.
pub struct Flags {
    pub free_on_close: bool,
    pub resizeable: bool,
    pub readonly: bool,
}

pub struct Mount {
    pub flags: Flags,
    pub capacity: nat,
}

pub struct Schema {
    pub open: bool,
    pub epoch: nat, // scoped to this connection
    pub shared: Bytes,
    pub image: Bytes,
    pub mount: Option<Mount>,
}

pub open spec fn image_ok(s: Schema) -> bool {
    &&& s.open
    &&& s.mount.is_some() ==> {
        let m = s.mount.unwrap();
        &&& s.image.len() <= m.capacity
        &&& m.flags.resizeable ==> m.flags.free_on_close
    }
}

pub enum Serialized {
    Null,
    Owned(Bytes), // detached allocation for sqlite3_free
    Borrowed(nat, Bytes),
}

pub open spec fn accessible(s: Schema, data: Serialized) -> bool {
    match data {
        Serialized::Null => false,
        Serialized::Owned(_) => true, // until released by the application
        Serialized::Borrowed(epoch, bytes) =>
            s.open && s.epoch == epoch && s.mount.is_some() && bytes == s.image,
    }
}

pub open spec fn sqlite3_serialize(
    s: Schema, resolved: bool, nocopy: bool, oom: bool, size: int, data: Serialized,
) -> bool {
    &&& image_ok(s)
    &&& size == (if resolved { s.image.len() as int } else { -1 })
    &&& data == (if !resolved { Serialized::Null }
        else if nocopy {
            if s.mount.is_some() { Serialized::Borrowed(s.epoch, s.image) }
            else { Serialized::Null }
        } else if oom || s.image.len() == 0 { Serialized::Null }
        else { Serialized::Owned(s.image) })
}

// Disposition of the INPUT. Borrowed requires a stable, unmodified caller
// buffer. Transferred requires the SQLite allocator. Released means the
// engine freed the buffer before returning an error.
pub enum Disposition { Caller, Borrowed, Transferred, Released }

pub open spec fn sqlite3_deserialize(
    s: Schema, resolved: bool, temp: bool, reader_or_backup: bool, buf: Bytes, n: i64,
    f: Flags, oom: bool, post: Schema, disposition: Disposition, rc: Code,
) -> bool {
    &&& image_ok(s)
    &&& 0 <= n <= buf.len() <= 0x7fff_ffff_ffff_ffff
    &&& f.resizeable ==> f.free_on_close
    &&& rc == (if !resolved || temp { Code::Error }
        else if reader_or_backup { Code::Busy }
        else if oom { Code::NoMem } else { Code::Ok })
    &&& disposition == (if rc == Code::Ok {
        if f.free_on_close { Disposition::Transferred } else { Disposition::Borrowed }
    } else if f.free_on_close { Disposition::Released } else { Disposition::Caller })
    &&& post == (if rc == Code::Ok {
        Schema { epoch: s.epoch + 1, image: buf.take(n as int),
            mount: Some(Mount { flags: f, capacity: buf.len() }), ..s }
    } else { s })
}

// A write to a mounted database must reserve capacity before publishing
// any change. A failed attempt also ends the NOCOPY lifetime guarantee.
pub open spec fn mount_write(s: Schema, image: Bytes, oom: bool, post: Schema, rc: Code) -> bool {
    let m = s.mount.unwrap();
    let grow = image.len() > m.capacity;
    &&& image_ok(s) && s.mount.is_some()
    &&& rc == (if m.flags.readonly { Code::ReadOnly }
        else if grow && !m.flags.resizeable { Code::Full }
        else if grow && oom { Code::NoMem } else { Code::Ok })
    &&& post == (if rc != Code::Ok { Schema { epoch: s.epoch + 1, ..s } }
        else {
            let capacity = if grow { image.len() } else { m.capacity };
            Schema { epoch: s.epoch + 1, image, mount: Some(Mount { capacity, ..m }), ..s }
        })
}

pub open spec fn close_image(s: Schema, post: Schema, release: bool) -> bool {
    &&& image_ok(s)
    &&& release == (s.mount.is_some() && s.mount.unwrap().flags.free_on_close)
    &&& post == (Schema { open: false, epoch: s.epoch + 1, mount: None, image: Seq::empty(), ..s })
}

pub proof fn deserialize_is_private_or_rolls_back(
    s: Schema, resolved: bool, temp: bool, busy: bool, buf: Bytes, n: i64, f: Flags, oom: bool,
    post: Schema, disposition: Disposition, rc: Code,
)
    requires sqlite3_deserialize(s, resolved, temp, busy, buf, n, f, oom, post, disposition, rc)
    ensures
        image_ok(post), post.shared == s.shared,
        rc != Code::Ok ==> post == s,
        rc != Code::Ok && f.free_on_close ==> disposition == Disposition::Released,
        rc == Code::Ok ==> sqlite3_serialize(post, true, true, false, n as int,
            Serialized::Borrowed(post.epoch, buf.take(n as int))),
        rc == Code::Ok && n > 0 ==> sqlite3_serialize(post, true, false, false, n as int,
            Serialized::Owned(buf.take(n as int))),
{}

pub proof fn mount_write_preserves_capacity_or_rejects(
    s: Schema, image: Bytes, oom: bool, post: Schema, rc: Code,
)
    requires mount_write(s, image, oom, post, rc)
    ensures
        image_ok(post), post.shared == s.shared,
        rc != Code::Ok ==> post.image == s.image && post.mount == s.mount,
        rc == Code::Ok ==> post.image == image && !s.mount.unwrap().flags.readonly,
        !s.mount.unwrap().flags.resizeable ==> post.mount.unwrap().capacity == s.mount.unwrap().capacity,
        !accessible(post, Serialized::Borrowed(s.epoch, s.image)),
{}

pub proof fn close_revokes_borrow_and_releases_transferred_buffer(
    s: Schema, buf: Bytes, n: i64, f: Flags, mounted: Schema, d: Disposition,
    closed: Schema, release: bool,
)
    requires
        sqlite3_deserialize(s, true, false, false, buf, n, f, false, mounted, d, Code::Ok),
        close_image(mounted, closed, release),
    ensures
        release == (d == Disposition::Transferred),
        !accessible(closed, Serialized::Borrowed(mounted.epoch, mounted.image)),
        accessible(closed, Serialized::Owned(mounted.image)),
{}

pub proof fn example_nocopy_without_mount_reports_size(s: Schema)
    requires image_ok(s), s.mount.is_none()
    ensures sqlite3_serialize(s, true, true, false, s.image.len() as int, Serialized::Null)
{}

} // verus!
