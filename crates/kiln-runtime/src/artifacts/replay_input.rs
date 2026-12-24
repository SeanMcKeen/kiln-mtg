//! Disk-spilled replay input. The legacy JSON object may order fields freely;
//! choices/concessions are decoded once into bounded-cache disposable SQLite.
use super::{corrupt, json_limits::JsonLimits, private_directory};
use crate::{Result, Workspace};
use kiln_engine::{Game, GameResult, GameSetup, replay::ReplayMetadata};
use kiln_types::PlayerId;
use rusqlite::{Connection, params};
use serde::{
    Deserialize,
    de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use std::{fmt, fs::File, io::BufReader, path::Path, sync::atomic::AtomicBool};

pub(super) struct ReplayInput {
    // Close SQLite before owned directory removal.
    connection: Connection,
    _directory: tempfile::TempDir,
    pub metadata: ReplayMetadata,
    pub choices: u64,
    has_concessions: bool,
}
impl ReplayInput {
    pub fn open(
        workspace: &Workspace,
        path: &Path,
        expected_choices: u64,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        crate::cancel::check(cancel)?;
        let directory = tempfile::Builder::new()
            .prefix("replay-input-")
            .tempdir_in(workspace.root().join(".kiln"))?;
        private_directory(directory.path())?;
        let connection = Connection::open(directory.path().join("input.sqlite"))?;
        connection.pragma_update(None, "journal_mode", "OFF")?;
        connection.pragma_update(None, "synchronous", "OFF")?;
        connection.pragma_update(None, "cache_size", -2048)?;
        connection.execute_batch(
            "CREATE TABLE choices(seq TEXT PRIMARY KEY,id TEXT NOT NULL,option INTEGER NOT NULL);
             CREATE TABLE concessions(seq TEXT PRIMARY KEY,offset TEXT NOT NULL,player INTEGER NOT NULL);
             CREATE INDEX concessions_at ON concessions(offset,seq); BEGIN;",
        )?;
        let mut parser = serde_json::Deserializer::from_reader(JsonLimits::new(BufReader::new(
            crate::cancel::Reader::new(File::open(path)?, cancel),
        )));
        let metadata = Envelope {
            connection: &connection,
            expected_choices,
        }
        .deserialize(&mut parser)
        .map_err(|error| corrupt(format!("original replay input: {error}")))?;
        parser
            .end()
            .map_err(|error| corrupt(format!("original replay trailing input: {error}")))?;
        crate::cancel::check(cancel)?;
        let (invalid, has_concessions): (bool, bool) = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM concessions WHERE offset>?1 OR player>=?2), EXISTS(SELECT 1 FROM concessions)",
            params![
                format!("{expected_choices:020}"),
                metadata.setup.decks.len()
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if invalid {
            return Err(corrupt(
                "replay concession offset/seat exceeds original setup",
            ));
        }
        Ok(Self {
            connection,
            _directory: directory,
            metadata,
            choices: expected_choices,
            has_concessions,
        })
    }
    pub fn visit_choices(&self, mut visit: impl FnMut(u64, u64, u32) -> Result<()>) -> Result<()> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT seq,id,option FROM choices ORDER BY seq")?;
        let mut rows = statement.query([])?;
        let mut index = 0u64;
        while let Some(row) = rows.next()? {
            let seq: String = row.get(0)?;
            let id: String = row.get(1)?;
            let option: u32 = row.get(2)?;
            let parsed = id
                .parse()
                .map_err(|_| corrupt("invalid spooled decision id"))?;
            if seq != format!("{index:020}") || id != format!("{parsed:020}") {
                return Err(corrupt("noncanonical spooled decision sequence/id"));
            }
            visit(index, parsed, option)?;
            index = index
                .checked_add(1)
                .ok_or_else(|| corrupt("spooled choice count overflow"))?;
        }
        if index != self.choices {
            return Err(corrupt("spooled choice count differs"));
        }
        Ok(())
    }
    pub fn concede_at(&self, game: &mut Game, index: u64, cancel: &AtomicBool) -> Result<()> {
        if !self.has_concessions {
            return Ok(());
        }
        let mut statement = self
            .connection
            .prepare_cached("SELECT player FROM concessions WHERE offset=?1 ORDER BY seq")?;
        let players = statement.query_map([format!("{index:020}")], |row| row.get::<_, u8>(0))?;
        for player in players {
            crate::cancel::check(cancel)?;
            game.concede(PlayerId(player?));
        }
        Ok(())
    }
}

struct Envelope<'a> {
    connection: &'a Connection,
    expected_choices: u64,
}
impl<'de> DeserializeSeed<'de> for Envelope<'_> {
    type Value = ReplayMetadata;
    fn deserialize<D: de::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for Envelope<'_> {
    type Value = ReplayMetadata;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a kiln replay object")
    }
    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let (mut format, mut engine, mut pool_hash, mut setup, mut final_hash, mut result) = (
            None::<String>,
            None::<String>,
            None::<u64>,
            None::<GameSetup>,
            None::<u64>,
            None::<Option<GameResult>>,
        );
        let mut seen = 0u16;
        while let Some(key) = map.next_key::<String>()? {
            let bit = match key.as_str() {
                "format" => 1,
                "engine" => 2,
                "pool_hash" => 4,
                "setup" => 8,
                "choices" => 16,
                "concessions" => 32,
                "final_hash" => 64,
                "result" => 128,
                "annotations" => 256,
                _ => 0,
            };
            if seen & bit != 0 {
                return Err(de::Error::custom("duplicate replay field"));
            }
            seen |= bit;
            match key.as_str() {
                "format" => format = Some(map.next_value()?),
                "engine" => engine = Some(map.next_value()?),
                "pool_hash" => pool_hash = Some(map.next_value()?),
                "setup" => setup = Some(map.next_value()?),
                "final_hash" => final_hash = Some(map.next_value()?),
                "result" => result = Some(map.next_value()?),
                "choices" => map.next_value_seed(Rows {
                    connection: self.connection,
                    expected_choices: self.expected_choices,
                    kind: RowKind::Choice,
                })?,
                "concessions" => map.next_value_seed(Rows {
                    connection: self.connection,
                    expected_choices: self.expected_choices,
                    kind: RowKind::Concession,
                })?,
                "annotations" => map.next_value_seed(Rows {
                    connection: self.connection,
                    expected_choices: self.expected_choices,
                    kind: RowKind::Annotation,
                })?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        if seen & 16 == 0 {
            return Err(de::Error::missing_field("choices"));
        }
        Ok(ReplayMetadata {
            format: format.ok_or_else(|| de::Error::missing_field("format"))?,
            engine: engine.ok_or_else(|| de::Error::missing_field("engine"))?,
            pool_hash: pool_hash.ok_or_else(|| de::Error::missing_field("pool_hash"))?,
            setup: setup.ok_or_else(|| de::Error::missing_field("setup"))?,
            final_hash: final_hash.ok_or_else(|| de::Error::missing_field("final_hash"))?,
            result: result.flatten(),
        })
    }
}
#[derive(Clone, Copy)]
enum RowKind {
    Choice,
    Concession,
    Annotation,
}
struct Rows<'a> {
    connection: &'a Connection,
    expected_choices: u64,
    kind: RowKind,
}
impl<'de> DeserializeSeed<'de> for Rows<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<(), D::Error> {
        deserializer.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for Rows<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("original replay rows")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        let mut count = 0u64;
        match self.kind {
            RowKind::Choice => {
                let mut insert = self
                    .connection
                    .prepare_cached("INSERT INTO choices VALUES(?1,?2,?3)")
                    .map_err(de::Error::custom)?;
                while let Some((id, option)) = seq.next_element::<(u64, u32)>()? {
                    if count >= self.expected_choices {
                        return Err(de::Error::custom("too many replay choices"));
                    }
                    insert
                        .execute(params![format!("{count:020}"), format!("{id:020}"), option])
                        .map_err(de::Error::custom)?;
                    count = count
                        .checked_add(1)
                        .ok_or_else(|| de::Error::custom("replay count overflow"))?;
                }
                if count != self.expected_choices {
                    return Err(de::Error::custom("original replay choice count differs"));
                }
            }
            RowKind::Concession => {
                let mut insert = self
                    .connection
                    .prepare_cached("INSERT INTO concessions VALUES(?1,?2,?3)")
                    .map_err(de::Error::custom)?;
                while let Some((offset, player)) = seq.next_element::<(u64, PlayerId)>()? {
                    if offset > self.expected_choices {
                        return Err(de::Error::custom("concession offset exceeds replay"));
                    }
                    insert
                        .execute(params![
                            format!("{count:020}"),
                            format!("{offset:020}"),
                            player.0
                        ])
                        .map_err(de::Error::custom)?;
                    count = count
                        .checked_add(1)
                        .ok_or_else(|| de::Error::custom("concession count overflow"))?;
                }
            }
            RowKind::Annotation => {
                while let Some((offset, _text)) = seq.next_element::<(u64, IgnoredString)>()? {
                    if offset >= self.expected_choices {
                        return Err(de::Error::custom("annotation offset exceeds replay"));
                    }
                }
            }
        }
        Ok(())
    }
}
struct IgnoredString;
impl<'de> Deserialize<'de> for IgnoredString {
    fn deserialize<D: de::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct Text;
        impl Visitor<'_> for Text {
            type Value = IgnoredString;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an annotation string")
            }
            fn visit_str<E: de::Error>(self, _text: &str) -> std::result::Result<Self::Value, E> {
                Ok(IgnoredString)
            }
        }
        deserializer.deserialize_str(Text)
    }
}
