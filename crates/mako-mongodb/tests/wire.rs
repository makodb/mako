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
    assert_eq!(
        wire::decode(&duplicate)
            .unwrap()
            .command_error
            .unwrap()
            .code,
        40433
    );
}

#[test]
fn checksum_is_verified_and_unknown_required_flags_are_rejected() {
    let mut bytes = message(doc! { "ping": 1, "$db": "admin" }, 1);
    let length = bytes.len() as i32 + 4;
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    let checksum = crc32c::crc32c(&bytes);
    bytes.extend(checksum.to_le_bytes());
    let request = wire::decode(&bytes).unwrap();
    let mut reply = Vec::new();
    wire::write_response(&mut reply, &request, 73, &doc! {"ok":1.0}).unwrap();
    assert_eq!(
        i32::from_le_bytes(reply[..4].try_into().unwrap()) as usize,
        reply.len()
    );
    assert_eq!(&reply[16..20], &1u32.to_le_bytes());
    let split = reply.len() - 4;
    assert_eq!(
        u32::from_le_bytes(reply[split..].try_into().unwrap()),
        crc32c::crc32c(&reply[..split])
    );
    assert_eq!(
        Document::from_reader(&mut &reply[21..split]).unwrap(),
        doc! {"ok":1.0}
    );
    bytes[27] ^= 1;
    assert!(wire::decode(&bytes).is_err());
    assert!(wire::decode(&message(doc! { "ping": 1 }, 4)).is_err());
    assert!(wire::decode(&message(doc! { "ping": 1 }, 1 << 23)).is_ok());
}

#[test]
fn transaction_duplicate_fields_keep_structural_and_depth_validation() {
    let mut fields = bson::to_vec(&doc! {"help":false}).unwrap();
    let extra = fields[4..fields.len() - 1].to_vec();
    fields.pop();
    fields.extend(extra);
    fields.push(0);
    let length = fields.len() as i32;
    fields[..4].copy_from_slice(&length.to_le_bytes());
    let command = |name: &str, fields: &[u8]| {
        let mut raw = bson::to_vec(&doc! {name:1,"$db":"admin"}).unwrap();
        raw.pop();
        raw.extend_from_slice(&fields[4..]);
        let length = raw.len() as i32;
        raw[..4].copy_from_slice(&length.to_le_bytes());
        let mut payload = vec![0; 5];
        payload.extend(raw);
        frame(OP_MSG, &payload)
    };
    assert!(wire::decode(&command("commitTransaction", &fields))
        .unwrap()
        .command_error
        .is_none());
    assert!(wire::decode(&command("abortTransaction", &fields))
        .unwrap()
        .command_error
        .is_none());
    assert!(wire::decode(&command("ping", &fields)).is_err());
    let deep = nested_frame(2000);
    let rejected = wire::decode(&command("commitTransaction", &deep[21..])).unwrap();
    assert_eq!(rejected.command_error.unwrap().code, 15);
    assert!(rejected.command.is_empty());
    let mut truncated = command("commitTransaction", &fields);
    truncated.pop();
    assert!(wire::decode(&truncated).is_err());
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
    assert_eq!(
        wire::decode(&frame(OP_MSG, &0i32.to_le_bytes()))
            .unwrap()
            .command_error
            .unwrap()
            .code,
        40587
    );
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

fn nested_frame(depth: usize) -> Vec<u8> {
    // Build raw bytes iteratively, independently of serializer recursion limits.
    let mut document = bson::to_vec(&doc! { "leaf": 1 }).unwrap();
    for _ in 0..depth {
        let mut parent = ((document.len() + 8) as i32).to_le_bytes().to_vec();
        parent.extend([3, b'x', 0]);
        parent.extend(document);
        parent.push(0);
        document = parent;
    }
    let mut payload = vec![0; 5];
    payload.extend(document);
    frame(OP_MSG, &payload)
}

#[test]
fn wire_depth_boundary_is_checked_before_owned_bson_decoding() {
    // Match the fixed connection-worker stack when decoding accepted documents.
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            for depth in [128, 179, 199, 200, 201, 2000] {
                let request = wire::decode(&nested_frame(depth)).unwrap();
                if depth <= 200 {
                    assert!(request.command_error.is_none(), "depth {depth}");
                    assert!(!request.command.is_empty());
                } else {
                    let error = request.command_error.unwrap();
                    assert_eq!(error.code, 15);
                    assert_eq!(error.name, "Overflow");
                    assert!(request.command.is_empty());
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn overflow_does_not_consume_or_execute_the_following_frame() {
    let first = nested_frame(2000);
    let ping = doc! { "ping": 1, "$db": "admin" };
    let mut input = Cursor::new([first, message(ping.clone(), 0)].concat());
    let rejected = wire::read_request(&mut input).unwrap().unwrap();
    assert_eq!(rejected.command_error.unwrap().code, 15);
    let following = wire::read_request(&mut input).unwrap().unwrap();
    assert!(following.command_error.is_none());
    assert_eq!(following.command, ping);
    assert!(wire::read_request(&mut input).unwrap().is_none());
}

#[test]
fn command_metadata_allowance_has_a_separate_bounded_size() {
    let mut command = doc! { "ping": 1, "$db": "admin", "padding": "" };
    let overhead = bson::to_vec(&command).unwrap().len();
    let padding = MAX_BSON_BYTES + 32 * 1024 - overhead;
    command.insert("padding", "x".repeat(padding));
    assert!(wire::decode(&message(command.clone(), 0)).is_ok());
    command.insert("padding", "x".repeat(padding + 1));
    assert_eq!(
        wire::decode(&message(command, 0))
            .unwrap()
            .command_error
            .unwrap()
            .code,
        10334
    );
}

#[test]
fn oversized_reply_reports_a_command_error_and_keeps_frame_boundaries() {
    let request = wire::decode(&message(doc! { "ping": 1 }, 0)).unwrap();
    let limit = MAX_BSON_BYTES + 32 * 1024;
    let mut body = doc! { "ok": 1.0, "padding": "" };
    let overhead = 21 + bson::to_vec(&body).unwrap().len();
    for length in [limit - 1, limit, limit + 1] {
        body.insert("padding", "x".repeat(length - overhead));
        let mut bytes = Vec::new();
        wire::write_response(&mut bytes, &request, 73, &body).unwrap();
        let first_length = i32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let first = Document::from_reader(&mut &bytes[21..]).unwrap();
        assert_eq!(i32::from_le_bytes(bytes[4..8].try_into().unwrap()), 73);
        assert_eq!(i32::from_le_bytes(bytes[8..12].try_into().unwrap()), 42);
        if length <= limit {
            assert_eq!(first_length, length);
            assert_eq!(first, body);
        } else {
            assert_eq!(first.get_i32("code").unwrap(), 10334);
            assert_eq!(first.get_f64("ok").unwrap(), 0.0);
            assert!(first
                .get_str("errmsg")
                .unwrap()
                .contains(&format!("Size: {length}")));
        }
        wire::write_response(&mut bytes, &request, 74, &doc! { "ok": 1.0 }).unwrap();
        let following = &bytes[first_length..];
        assert_eq!(i32::from_le_bytes(following[4..8].try_into().unwrap()), 74);
        assert_eq!(
            Document::from_reader(&mut &following[21..]).unwrap(),
            doc! { "ok": 1.0 }
        );
    }
}

#[test]
fn cursor_envelopes_preserve_maximum_depth_documents() {
    use bson::{Bson, JavaScriptCodeWithScope};
    let request = wire::decode(&message(doc! { "ping": 1 }, 0)).unwrap();
    for kind in ["object", "array", "scope"] {
        let mut value = Bson::String("leaf".into());
        for _ in 0..if kind == "scope" { 100 } else { 200 } {
            value = match kind {
                "object" => Bson::Document(doc! { "x": value }),
                "array" => Bson::Array(vec![value]),
                _ => Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope {
                    code: "x".into(),
                    scope: doc! { "x": value },
                }),
            };
        }
        let body = doc! { "ok": 1.0, "cursor": {
            "id": 0i64, "ns": "depth.rows", "firstBatch": [{ "a": value }]
        }};
        let mut bytes = Vec::new();
        wire::write_response(&mut bytes, &request, 75, &body).unwrap();
        assert_eq!(&bytes[21..], bson::to_vec(&body).unwrap());
    }
}
