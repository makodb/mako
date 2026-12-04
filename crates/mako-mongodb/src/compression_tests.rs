use super::*;
use crate::wire;
use bson::{doc, spec::BinarySubtype, Binary};
use std::io::Cursor;

fn binary(bytes: Vec<u8>) -> Bson {
    Bson::Binary(Binary {
        subtype: BinarySubtype::Generic,
        bytes,
    })
}

fn integer(bytes: &[u8]) -> i32 {
    i32::from_le_bytes(bytes.try_into().unwrap())
}

fn response(frame: &[u8]) -> Document {
    assert_eq!(integer(&frame[..4]) as usize, frame.len());
    let mut opcode = integer(&frame[12..16]);
    let response_to = integer(&frame[8..12]);
    let mut compressor = Bson::Null;
    let mut plain = frame.to_vec();
    if opcode == wire::OP_COMPRESSED {
        opcode = integer(&frame[16..20]);
        let length = integer(&frame[20..24]) as usize;
        let algorithm = Algorithm::from_id(frame[24]).unwrap();
        compressor = Bson::Int32(frame[24] as i32);
        let body = mako_mongodb_compression::decompress(&frame[25..], length, algorithm).unwrap();
        plain.truncate(16);
        plain[..4].copy_from_slice(&((length + 16) as i32).to_le_bytes());
        plain[12..16].copy_from_slice(&opcode.to_le_bytes());
        plain.extend(body);
    }
    let flags = integer(&plain[16..20]);
    let mut body = if opcode == wire::OP_MSG {
        assert_eq!(plain[20], 0);
        let end = if flags & 1 != 0 {
            let end = plain.len() - 4;
            assert_eq!(crc32c::crc32c(&plain[..end]), integer(&plain[end..]) as u32);
            end
        } else {
            plain.len()
        };
        plain[21..end].to_vec()
    } else {
        assert_eq!(opcode, wire::OP_REPLY);
        assert_eq!(integer(&plain[32..36]), 1);
        plain[36..].to_vec()
    };
    let value = crate::codec::decode(&body).unwrap();
    if value.contains_key("maxWireVersion") {
        let mut stable = doc! {"ok":value.get("ok").unwrap().clone()};
        if let Some(compression) = value.get("compression") {
            stable.insert("compression", compression.clone());
        }
        body = crate::codec::encode(&stable).unwrap();
    }
    doc! {"compressor":compressor,"opcode":opcode,"response_to":response_to,"flags":flags,"reply":binary(body)}
}

#[test]
fn captured_compressed_and_legacy_exchanges_preserve_connection_behavior() {
    let rows = include_str!("../tests/fixtures/compression.tsv");
    assert_eq!(rows.lines().count(), 383);
    assert_histories(rows);
}

#[test]
fn structural_bson_errors_preserve_diagnostics_and_connection_behavior() {
    let rows = include_str!("../tests/fixtures/wire_bson.tsv");
    assert_eq!(rows.lines().count(), 390);
    assert_histories(rows);
}

#[test]
fn malformed_message_sections_preserve_reply_and_close_behavior() {
    let rows = include_str!("../tests/fixtures/wire_bson_envelopes.tsv");
    assert_eq!(rows.lines().count(), 228);
    assert_histories(rows);
}

fn assert_histories(rows: &str) {
    let mut differences = Vec::new();
    for row in rows.lines() {
        let bytes = row
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        let case = crate::codec::decode(&bytes).unwrap();
        let input = case.get_binary_generic("input").unwrap();
        let mut reader = Cursor::new(input.as_slice());
        let mut negotiation = Negotiation::default();
        let mut replies = Vec::new();
        let closed = loop {
            let request = match wire::read_request(&mut reader) {
                Ok(Some(request)) => request,
                Ok(None) => break false,
                Err(_) => break true,
            };
            let mut reply = match &request.command_error {
                Some(error) => error.response(),
                None => crate::command::execute_with_raw(
                    &request.command,
                    request.ordered_command.as_deref(),
                    request.has_document_sequences,
                    1,
                ),
            };
            if reply.get_f64("ok") == Ok(1.0)
                && matches!(
                    request
                        .command
                        .keys()
                        .next()
                        .and_then(bson::FieldName::as_str),
                    Some("hello" | "isMaster" | "ismaster")
                )
            {
                negotiation.accept(&request.command, &mut reply).unwrap();
            }
            let mut frame = Vec::new();
            wire::write_response(&mut frame, &request, 7, &reply).unwrap();
            if !frame.is_empty() {
                replies.push(Bson::Document(response(&frame)));
            }
        };
        let actual = doc! {"closed":closed,"replies":replies};
        let expected = case.get_document("expected").unwrap();
        if &actual != expected {
            differences.push((
                case.get_str("case").unwrap().to_owned(),
                actual,
                expected.clone(),
            ));
        }
    }
    assert!(
        differences.is_empty(),
        "{} mismatches: {:?}",
        differences.len(),
        &differences[..differences.len().min(8)]
    );
}
