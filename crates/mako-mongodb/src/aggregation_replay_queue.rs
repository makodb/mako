//! Only traces that explicitly mark independent sequences may be split.
//! Peek at one BSON field before allocating or decoding a whole fixture.
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    ops::Range,
    path::PathBuf,
};

pub(super) struct Part {
    pub path: PathBuf,
    bytes: Range<u64>,
}

impl Part {
    pub fn read(&self) -> String {
        let mut file = File::open(&self.path).unwrap();
        file.seek(SeekFrom::Start(self.bytes.start)).unwrap();
        let mut text = String::new();
        file.take(self.bytes.end - self.bytes.start)
            .read_to_string(&mut text)
            .unwrap();
        text
    }
}

fn marker() -> String {
    // The trace format is one hex-encoded BSON document per line. Ignore
    // the variable four-byte size and the document's trailing NUL.
    let doc = crate::codec::encode(&bson::doc! {"freshStore":true}).unwrap();
    use std::fmt::Write;
    let mut marker = String::new();
    for b in &doc[4..doc.len() - 1] {
        write!(marker, "{b:02x}").unwrap();
    }
    marker
}

fn append(path: PathBuf, split: bool, marker: &str, tasks: &mut Vec<Part>) {
    let file = File::open(&path).unwrap();
    let size = file.metadata().unwrap().len();
    let mut reader = BufReader::new(file);
    let marked = |line: &[u8]| {
        line.get(8..)
            .is_some_and(|body| body.starts_with(marker.as_bytes()))
    };
    let mut start = 0;
    if split && marked(reader.fill_buf().unwrap()) {
        let mut pos = 0;
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).unwrap() > 0 {
            if pos > start && marked(&line) {
                tasks.push(Part {
                    path: path.clone(),
                    bytes: start..pos,
                });
                start = pos;
            }
            pos += line.len() as u64;
            line.clear();
        }
        assert_eq!(pos, size);
    }
    tasks.push(Part {
        path,
        bytes: start..size,
    });
}

pub(super) fn schedule(paths: Vec<PathBuf>, split: bool) -> Vec<Part> {
    let marker = marker();
    let mut parts = Vec::new();
    for path in paths {
        append(path, split, &marker, &mut parts);
    }
    parts.sort_by_key(|p| p.bytes.end - p.bytes.start);
    parts
}

#[test]
fn only_explicit_boundaries_start_fresh_stores() {
    let dir = tempfile::tempdir().unwrap();
    let name = dir.path().join("test.hex");
    let start = format!("20000000{}00\n", marker());
    let row = "0500000000\n";
    let full = format!("{start}{row}{start}{row}{row}");
    std::fs::write(&name, &full).unwrap();
    let parts = schedule(vec![name.clone()], true);
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].read(), format!("{start}{row}"));
    assert_eq!(parts[1].read(), format!("{start}{row}{row}"));
    let parts = schedule(vec![name.clone()], false);
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].read(), full);
    std::fs::write(&name, format!("{row}{start}")).unwrap();
    assert_eq!(schedule(vec![name], true).len(), 1);
}
