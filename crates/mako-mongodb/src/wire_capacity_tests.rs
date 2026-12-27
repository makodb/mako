use super::*;
use bson::doc;

fn batch_frame(count: usize, flags: u32) -> Vec<u8> {
    let mut frame = Vec::new();
    for value in [0, 51, 0, OP_MSG, flags as i32] {
        frame.extend(value.to_le_bytes());
    }
    frame.push(0);
    let mut command = doc! { "insert": "collection", "$db": "db" };
    if flags & 2 != 0 {
        command.insert("writeConcern", doc! { "w": 0 });
    }
    frame.extend(crate::codec::encode(&command).unwrap());
    frame.push(1);
    let name = b"documents\0";
    let empty = [5u8, 0, 0, 0, 0];
    let bytes = 4 + name.len() + empty.len() * count;
    frame.extend((bytes as i32).to_le_bytes());
    frame.extend(name);
    frame.extend(empty.repeat(count));
    let size = frame.len() + if flags & 1 != 0 { 4 } else { 0 };
    frame[..4].copy_from_slice(&(size as i32).to_le_bytes());
    if flags & 1 != 0 {
        frame.extend(crc32c::crc32c(&frame).to_le_bytes());
    }
    frame
}

#[test]
fn batch_capacity_rejects_whole_sequence_and_preserves_next_frame() {
    let mut data = batch_frame(MAX_WRITE_BATCH_SIZE + 1, 1);
    let mut next = batch_frame(1, 0);
    next[4..8].copy_from_slice(&52i32.to_le_bytes());
    data.extend(next);
    let mut reader = data.as_slice();
    let rejected = read_request(&mut reader).unwrap().unwrap();
    assert_eq!(rejected.id, 51);
    assert_eq!(rejected.reply, ReplyKind::Message);
    assert!(rejected.checksum);
    assert!(!rejected.more_to_come);
    assert!(rejected.command.is_empty());
    assert_eq!(rejected.command_error.unwrap().code, 16);
    let accepted = read_request(&mut reader).unwrap().unwrap();
    assert_eq!(accepted.id, 52);
    assert!(accepted.command_error.is_none());
    assert_eq!(accepted.command.get_array("documents").unwrap().len(), 1);
    assert!(read_request(&mut reader).unwrap().is_none());
}

#[test]
fn batch_capacity_retains_silence_for_unacknowledged_oversize_write() {
    let request = decode(&batch_frame(MAX_WRITE_BATCH_SIZE + 1, 2)).unwrap();
    assert!(request.more_to_come);
    assert_eq!(request.command_error.unwrap().code, 16);
    assert!(request.command.is_empty());
}

#[test]
fn batch_capacity_accepts_the_entire_advertised_count() {
    let request = decode(&batch_frame(MAX_WRITE_BATCH_SIZE, 0)).unwrap();
    assert!(request.command_error.is_none());
    assert_eq!(
        request.command.get_array("documents").unwrap().len(),
        MAX_WRITE_BATCH_SIZE
    );
}
