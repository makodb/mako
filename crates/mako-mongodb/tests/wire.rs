use bson::{doc, Document};
use mako_mongodb::{
    wire::{self, ReplyKind, OP_MSG, OP_QUERY},
    MAX_BSON_BYTES, MAX_MESSAGE_BYTES,
};
use std::io::Cursor;

fn frame(opcode: i32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for value in [(16 + payload.len()) as i32, 42, 0, opcode] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(payload);
    bytes
}

fn message(body: Document, flags: u32) -> Vec<u8> {
    let mut payload = flags.to_le_bytes().to_vec();
    payload.push(0);
    payload.extend(bson::to_vec(&body).unwrap());
    frame(OP_MSG, &payload)
}

#[test]
fn modern_request_and_response_preserve_ids_and_bson_types() {
    let command = doc! { "find": "items", "$db": "test", "filter": { "n": 9i64, "date": bson::DateTime::from_millis(17) } };
    let request = wire::decode(&message(command.clone(), 0)).unwrap();
    assert_eq!(request.id, 42);
    assert_eq!(request.command, command);
    assert_eq!(request.reply, ReplyKind::Message);
    let mut reply = Vec::new();
    wire::write_response(&mut reply, &request, 73, &doc! { "ok": 1.0 }).unwrap();
    assert_eq!(i32::from_le_bytes(reply[8..12].try_into().unwrap()), 42);
    assert_eq!(i32::from_le_bytes(reply[4..8].try_into().unwrap()), 73);
    assert_eq!(
        Document::from_reader(&mut &reply[21..]).unwrap(),
        doc! { "ok": 1.0 }
    );
}

#[test]
fn driver_legacy_handshake_gets_a_legacy_reply() {
    let mut payload = 0i32.to_le_bytes().to_vec();
    payload.extend(b"admin.$cmd\0");
    payload.extend(0i32.to_le_bytes());
    payload.extend((-1i32).to_le_bytes());
    payload.extend(bson::to_vec(&doc! { "ismaster": 1, "helloOk": true }).unwrap());
    let request = wire::decode(&frame(OP_QUERY, &payload)).unwrap();
    assert_eq!(request.command.get_str("$db").unwrap(), "admin");
    assert_eq!(request.reply, ReplyKind::Legacy);
    let mut reply = Vec::new();
    wire::write_response(&mut reply, &request, 3, &doc! { "ok": 1.0 }).unwrap();
    assert_eq!(i32::from_le_bytes(reply[12..16].try_into().unwrap()), 1);
    assert_eq!(
        Document::from_reader(&mut &reply[36..]).unwrap(),
        doc! { "ok": 1.0 }
    );
}

#[test]
fn document_sequences_decode_and_cannot_overwrite_body_fields() {
    let mut payload = 0i32.to_le_bytes().to_vec();
    payload.push(0);
    payload.extend(bson::to_vec(&doc! { "insert": "items", "$db": "test" }).unwrap());
    let mut sequence = b"documents\0".to_vec();
    sequence.extend(bson::to_vec(&doc! { "_id": 1 }).unwrap());
    sequence.extend(bson::to_vec(&doc! { "_id": 2 }).unwrap());
    payload.push(1);
    payload.extend(((sequence.len() + 4) as i32).to_le_bytes());
    payload.extend(&sequence);
    let request = wire::decode(&frame(OP_MSG, &payload)).unwrap();
    assert_eq!(request.command.get_array("documents").unwrap().len(), 2);

    let mut duplicate = message(doc! { "insert": "items", "documents": [] }, 0);
    duplicate.push(1);
    duplicate.extend(((sequence.len() + 4) as i32).to_le_bytes());
    duplicate.extend(sequence);
    let length = duplicate.len() as i32;
    duplicate[..4].copy_from_slice(&length.to_le_bytes());
    assert!(wire::decode(&duplicate).is_err());
}

#[test]
fn checksum_is_verified_and_unknown_required_flags_are_rejected() {
    let mut bytes = message(doc! { "ping": 1, "$db": "admin" }, 1);
    let length = bytes.len() as i32 + 4;
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    let checksum = crc32c::crc32c(&bytes);
    bytes.extend(checksum.to_le_bytes());
    assert!(wire::decode(&bytes).is_ok());
    bytes[27] ^= 1;
    assert!(wire::decode(&bytes).is_err());
    assert!(wire::decode(&message(doc! { "ping": 1 }, 4)).is_err());
    assert!(wire::decode(&message(doc! { "ping": 1 }, 1 << 23)).is_ok());
}

#[test]
fn unacknowledged_requests_never_receive_a_response() {
    let request = wire::decode(&message(doc! { "insert": "items" }, 2)).unwrap();
    let mut reply = Vec::new();
    wire::write_response(&mut reply, &request, 1, &doc! { "ok": 1.0 }).unwrap();
    assert!(reply.is_empty());
}

#[test]
fn truncations_oversized_lengths_and_empty_bodies_are_rejected() {
    let bytes = message(doc! { "ping": 1, "$db": "admin" }, 0);
    for length in 0..bytes.len() {
        assert!(
            wire::decode(&bytes[..length]).is_err(),
            "truncation {length}"
        );
    }
    assert!(wire::decode(&frame(OP_MSG, &0i32.to_le_bytes())).is_err());
    let oversized = (MAX_MESSAGE_BYTES as i32 + 1).to_le_bytes();
    assert!(wire::read_request(&mut Cursor::new(oversized)).is_err());
    assert!(wire::read_request(&mut Cursor::new(Vec::<u8>::new()))
        .unwrap()
        .is_none());
    assert!(wire::read_request(&mut Cursor::new(vec![1, 2])).is_err());
}

#[test]
fn concatenated_frames_remain_separate() {
    let bytes = message(doc! { "ping": 1, "$db": "admin" }, 0);
    let mut input = Cursor::new([bytes.clone(), bytes].concat());
    assert!(wire::read_request(&mut input).unwrap().is_some());
    assert!(wire::read_request(&mut input).unwrap().is_some());
    assert!(wire::read_request(&mut input).unwrap().is_none());
}

#[test]
fn deeply_nested_input_is_rejected_before_owned_bson_decoding() {
    // Build raw bytes iteratively so the fixture does not depend on the BSON
    // serializer's own recursion policy.
    let mut document = bson::to_vec(&doc! { "leaf": 1 }).unwrap();
    for _ in 0..140 {
        let mut parent = ((document.len() + 8) as i32).to_le_bytes().to_vec();
        parent.extend([3, b'x', 0]);
        parent.extend(document);
        parent.push(0);
        document = parent;
    }
    let mut payload = vec![0; 5];
    payload.extend(document);
    let error = wire::decode(&frame(OP_MSG, &payload)).unwrap_err();
    assert!(error.to_string().contains("nesting"));
}

#[test]
fn command_metadata_allowance_has_a_separate_bounded_size() {
    let mut command = doc! { "ping": 1, "$db": "admin", "padding": "" };
    let overhead = bson::to_vec(&command).unwrap().len();
    let padding = MAX_BSON_BYTES + 32 * 1024 - overhead;
    command.insert("padding", "x".repeat(padding));
    assert!(wire::decode(&message(command.clone(), 0)).is_ok());
    command.insert("padding", "x".repeat(padding + 1));
    assert!(wire::decode(&message(command, 0)).is_err());
}
