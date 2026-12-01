//! Preserve the binary Option<Participant> field in existing Entry encodings.
//! Tags 0/1/2 keep their old bytes. Tag 2 adds a writer claim after the original
//! payload; tag 3 additionally records granted reader exclusion. Older readers
//! reject unfamiliar tags rather than silently dropping required ownership.
//! Tag 4 adds connection exclusion and always implies reader exclusion.
//! Tag 5 contains the bounded per-catalog writer collection.
//! This also works inside checkpoint maps and vectors: no EOF-based fallback.
use super::{Outcome, Participant};
use crate::protocol::{redo::Row, wire::GatewayReceipt};
use serde::{
    de::{Error, SeqAccess, Visitor},
    ser::SerializeTuple,
    Deserialize, Deserializer, Serialize, Serializer,
};

pub(super) fn serialize<S: Serializer>(
    participant: &Option<Participant>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if participant.as_ref().is_some_and(|p| !valid(p)) {
        return Err(serde::ser::Error::custom(
            "invalid prepared ownership metadata",
        ));
    }
    if serializer.is_human_readable() {
        return participant.serialize(serializer);
    }
    let Some(p) = participant else {
        let mut tuple = serializer.serialize_tuple(1)?;
        tuple.serialize_element(&0u8)?;
        return tuple.end();
    };
    let mut tuple = serializer.serialize_tuple(if p.writer.is_some() || p.writers.is_some() {
        3
    } else {
        2
    })?;
    tuple.serialize_element(&if p.writers.is_some() {
        5u8
    } else if p.connection_exclusion {
        4u8
    } else if p.reader_exclusion {
        3u8
    } else if p.writer.is_some() {
        2u8
    } else {
        1u8
    })?;
    tuple.serialize_element(&(&p.rows, &p.outcome, &p.receipt))?;
    if let Some(writer) = &p.writer {
        tuple.serialize_element(writer)?;
    }
    if let Some(writers) = &p.writers {
        tuple.serialize_element(writers)?;
    }
    tuple.end()
}

#[derive(Deserialize)]
struct LegacyParticipant {
    rows: Option<Vec<Row>>,
    outcome: Option<Outcome>,
    receipt: Option<GatewayReceipt>,
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Participant>, D::Error> {
    if deserializer.is_human_readable() {
        let value = Option::<Participant>::deserialize(deserializer)?;
        if value.as_ref().is_some_and(|p| !valid(p)) {
            return Err(D::Error::custom("invalid prepared ownership metadata"));
        }
        return Ok(value);
    }
    struct Decode;
    impl<'de> Visitor<'de> for Decode {
        type Value = Option<Participant>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a legacy or writer-bearing participant")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let tag: u8 = seq
                .next_element()?
                .ok_or_else(|| A::Error::custom("missing participant tag"))?;
            match tag {
                0 => Ok(None),
                1..=5 => {
                    let p: LegacyParticipant = seq
                        .next_element()?
                        .ok_or_else(|| A::Error::custom("missing participant"))?;
                    let writer = if (2..=4).contains(&tag) {
                        if p.rows.is_none() || p.receipt.is_some() {
                            return Err(A::Error::custom("invalid prepared writer metadata"));
                        }
                        Some(
                            seq.next_element()?
                                .ok_or_else(|| A::Error::custom("missing writer claim"))?,
                        )
                    } else {
                        None
                    };
                    let writers = if tag == 5 {
                        Some(
                            seq.next_element()?
                                .ok_or_else(|| A::Error::custom("missing catalog writers"))?,
                        )
                    } else {
                        None
                    };
                    let participant = Participant {
                        rows: p.rows,
                        outcome: p.outcome,
                        receipt: p.receipt,
                        writer,
                        reader_exclusion: (3..=4).contains(&tag),
                        connection_exclusion: tag == 4,
                        writers,
                    };
                    if !valid(&participant) {
                        return Err(A::Error::custom("invalid prepared ownership metadata"));
                    }
                    Ok(Some(participant))
                }
                _ => Err(A::Error::custom("unknown participant tag")),
            }
        }
    }
    deserializer.deserialize_tuple(3, Decode)
}

pub(super) fn valid(p: &Participant) -> bool {
    if let Some(writers) = &p.writers {
        return p.writer.is_none()
            && !p.reader_exclusion
            && !p.connection_exclusion
            && p.receipt.is_none()
            && p.rows.as_ref().is_some_and(|rows| {
                rows.iter()
                    .all(|row| writers.contains_key(u64::from(row.table), &row.key))
            });
    }
    let writer_valid = p.writer.is_none() || (p.rows.is_some() && p.receipt.is_none());
    let exclusion_valid = !p.reader_exclusion
        || p.writer.as_ref().is_some_and(|writer| {
            writer.mode == crate::protocol::write_reservations::Mode::Reserved
        });
    writer_valid && exclusion_valid && (!p.connection_exclusion || p.reader_exclusion)
}
