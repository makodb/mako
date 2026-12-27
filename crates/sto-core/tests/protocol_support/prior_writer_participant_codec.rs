//! Preserve the binary Option<Participant> field in existing Entry encodings.
//! Tags 0/1 keep their old bytes. Tag 2 adds a writer claim after the original
//! participant payload. Old readers reject tag 2 rather than dropping the claim.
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
    if serializer.is_human_readable() {
        return participant.serialize(serializer);
    }
    let Some(p) = participant else {
        let mut tuple = serializer.serialize_tuple(1)?;
        tuple.serialize_element(&0u8)?;
        return tuple.end();
    };
    if p.writer.is_some() && (p.rows.is_none() || p.receipt.is_some()) {
        return Err(serde::ser::Error::custom(
            "invalid prepared writer metadata",
        ));
    }
    let mut tuple = serializer.serialize_tuple(if p.writer.is_some() { 3 } else { 2 })?;
    tuple.serialize_element(&if p.writer.is_some() { 2u8 } else { 1u8 })?;
    tuple.serialize_element(&(&p.rows, &p.outcome, &p.receipt))?;
    if let Some(writer) = &p.writer {
        tuple.serialize_element(writer)?;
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
        return Option::<Participant>::deserialize(deserializer);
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
                1 | 2 => {
                    let p: LegacyParticipant = seq
                        .next_element()?
                        .ok_or_else(|| A::Error::custom("missing participant"))?;
                    let writer = if tag == 2 {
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
                    Ok(Some(Participant {
                        rows: p.rows,
                        outcome: p.outcome,
                        receipt: p.receipt,
                        writer,
                    }))
                }
                _ => Err(A::Error::custom("unknown participant tag")),
            }
        }
    }
    deserializer.deserialize_tuple(3, Decode)
}
