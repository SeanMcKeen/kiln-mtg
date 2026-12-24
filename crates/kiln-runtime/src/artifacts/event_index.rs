//! Stream the unchanged kiln-event-index/1 object. Only one bounded segment's
//! decoded offsets are resident; callbacks must discard partial work on error.
use super::{SEGMENT_BYTES, SEGMENT_ROWS, corrupt, json_limits::JsonLimits, new_file};
use crate::{Error, Result};
use kiln_protocol::workspace::{U64, artifacts::EventSegment};
use serde::{
    Deserialize,
    de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor},
};
use std::{
    fmt,
    fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::Path,
};

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Counts {
    pub segments: u64,
    pub events: u64,
}
struct State<'a> {
    visit: &'a mut dyn FnMut(EventSegment) -> Result<()>,
    error: Option<Error>,
    counts: Counts,
}
impl State<'_> {
    fn accept(&mut self, row: EventSegment) -> Result<()> {
        self.counts.events = validate(&row, self.counts)?;
        self.counts.segments = self
            .counts
            .segments
            .checked_add(1)
            .ok_or_else(|| corrupt("segment count overflow"))?;
        (self.visit)(row)
    }
}
pub(super) fn visit_controlled(
    path: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    mut visit: impl FnMut(EventSegment) -> Result<()>,
) -> Result<Counts> {
    crate::cancel::check(cancel)?;
    super::require_file(path)?;
    let mut state = State {
        visit: &mut visit,
        error: None,
        counts: Counts::default(),
    };
    let mut parser = serde_json::Deserializer::from_reader(JsonLimits::new(BufReader::new(
        crate::cancel::Reader::new(File::open(path)?, cancel),
    )));
    let result = Envelope(&mut state)
        .deserialize(&mut parser)
        .and_then(|()| parser.end());
    if let Some(error) = state.error {
        return Err(error);
    }
    result.map_err(|error| corrupt(format!("event index: {error}")))?;
    Ok(state.counts)
}

pub(super) fn finish(directory: &Path, expected: Counts) -> Result<()> {
    let mut input = BufReader::new(File::open(directory.join("event-segments.jsonl"))?);
    let mut out = BufWriter::new(new_file(&directory.join("events.index.json"))?);
    out.write_all(b"{\"format\":\"kiln-event-index/1\",\"segments\":[")?;
    let mut counts = Counts::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = input
            .by_ref()
            .take(SEGMENT_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if size == 0 {
            break;
        }
        if line.len() > SEGMENT_BYTES || line.last() != Some(&b'\n') {
            return Err(corrupt(
                "segment metadata row exceeds its limit or lacks LF",
            ));
        }
        let row: BoundedSegment = serde_json::from_slice(&line)?;
        counts.events = validate(&row.0, counts)?;
        if counts.segments > 0 {
            out.write_all(b",")?;
        }
        serde_json::to_writer(&mut out, &row.0)?;
        counts.segments = counts
            .segments
            .checked_add(1)
            .ok_or_else(|| corrupt("segment count overflow"))?;
    }
    if counts.segments != expected.segments || counts.events != expected.events {
        return Err(corrupt("streamed event index counts differ"));
    }
    out.write_all(b"]}\n")?;
    out.flush()?;
    out.get_ref().sync_all()?;
    Ok(())
}
fn validate(row: &EventSegment, counts: Counts) -> Result<u64> {
    if row.file != format!("events/{:06}.jsonl.zst", counts.segments)
        || row.first_seq.0 != counts.events
        || row.rows == 0
        || row.rows as usize > SEGMENT_ROWS
        || row.decoded_bytes as usize > SEGMENT_BYTES
        || row.decoded_offsets.len() != row.rows as usize
        || row.decoded_offsets.first() != Some(&0)
        || row.last_turn < row.first_turn
        || row.decoded_offsets.windows(2).any(|w| w[0] >= w[1])
        || row
            .decoded_offsets
            .last()
            .is_some_and(|last| *last >= row.decoded_bytes)
    {
        return Err(corrupt("invalid event segment index"));
    }
    counts
        .events
        .checked_add(u64::from(row.rows))
        .ok_or_else(|| corrupt("event index count overflow"))
}

struct Envelope<'a, 'b>(&'a mut State<'b>);
impl<'de> DeserializeSeed<'de> for Envelope<'_, '_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        d.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for Envelope<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an event index")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
        let mut format = None::<String>;
        let mut segments = false;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "format" if format.is_none() => format = Some(map.next_value()?),
                "segments" if !segments => {
                    segments = true;
                    map.next_value_seed(Segments(&mut *self.0))?;
                }
                "format" | "segments" => {
                    return Err(de::Error::custom("duplicate event index field"));
                }
                _ => return Err(de::Error::unknown_field(&key, &["format", "segments"])),
            }
        }
        if format.as_deref() != Some("kiln-event-index/1") || !segments {
            return Err(de::Error::custom(
                "event index format/segments missing or invalid",
            ));
        }
        Ok(())
    }
}
struct Segments<'a, 'b>(&'a mut State<'b>);
impl<'de> DeserializeSeed<'de> for Segments<'_, '_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for Segments<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("event segments")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        while let Some(row) = seq.next_element::<BoundedSegment>()? {
            if let Err(error) = self.0.accept(row.0) {
                self.0.error = Some(error);
                return Err(de::Error::custom("event index consumer stopped"));
            }
        }
        Ok(())
    }
}
struct BoundedSegment(EventSegment);
impl<'de> Deserialize<'de> for BoundedSegment {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            file: String,
            first_seq: U64,
            rows: u32,
            first_turn: u32,
            last_turn: u32,
            #[serde(deserialize_with = "offsets")]
            decoded_offsets: Vec<u32>,
            decoded_bytes: u32,
        }
        let row = Fields::deserialize(d)?;
        Ok(Self(EventSegment {
            file: row.file,
            first_seq: row.first_seq,
            rows: row.rows,
            first_turn: row.first_turn,
            last_turn: row.last_turn,
            decoded_offsets: row.decoded_offsets,
            decoded_bytes: row.decoded_bytes,
        }))
    }
}
fn offsets<'de, D: de::Deserializer<'de>>(d: D) -> std::result::Result<Vec<u32>, D::Error> {
    struct Offsets;
    impl<'de> Visitor<'de> for Offsets {
        type Value = Vec<u32>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("at most 1024 decoded offsets")
        }
        fn visit_seq<A: SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut values = Vec::new();
            while let Some(offset) = seq.next_element()? {
                if values.len() >= SEGMENT_ROWS {
                    return Err(de::Error::custom("too many decoded event offsets"));
                }
                values.push(offset);
            }
            Ok(values)
        }
    }
    d.deserialize_seq(Offsets)
}
