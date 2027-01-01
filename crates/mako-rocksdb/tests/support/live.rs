use mako_rocksdb::DB;
use std::{
    io, thread,
    time::{Duration, Instant},
};

// A flush can schedule a metadata compaction, and obsolete files may still
// be disappearing. Require two identical, complete walks bracketed by idle
// samples. Only use this for the baseline, never to retry the operation or
// the comparison that follows it.
pub fn baseline<T: PartialEq>(dbs: &[&DB], read: impl Fn() -> io::Result<T>) -> T {
    let idle = || {
        dbs.iter().all(|db| {
            db.property_int_value("mako.native-background-busy")
                .unwrap()
                .expect("native flush and compaction status")
                == 0
        })
    };
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut previous = None;
    loop {
        assert!(Instant::now() < deadline, "live database did not settle");
        previous = if idle() {
            match read() {
                Ok(files) if idle() => {
                    if previous.as_ref() == Some(&files) {
                        return files;
                    }
                    Some(files)
                }
                Ok(_) => None,
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => panic!("reading live database: {e}"),
            }
        } else {
            None
        };
        thread::sleep(Duration::from_millis(10));
    }
}
