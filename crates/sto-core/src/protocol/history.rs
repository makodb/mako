//! Time-based retention shared by configuration, the control protocol and the
//! read-only API. Keep "not specified" distinct from an explicit keep-all.
use crate::clock::MakoTimestamp;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryWindow {
    Seconds(u64),
    KeepAll,
}

impl Default for HistoryWindow {
    fn default() -> Self {
        Self::Seconds(300)
    }
}

impl std::str::FromStr for HistoryWindow {
    type Err = &'static str;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "keep_all" => Ok(Self::KeepAll),
            _ => text
                .parse()
                .map(Self::Seconds)
                .map_err(|_| "expected a number of seconds or keep_all"),
        }
    }
}

impl Serialize for HistoryWindow {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        if ser.is_human_readable() {
            return match self {
                Self::Seconds(n) => ser.serialize_u64(*n),
                Self::KeepAll => ser.serialize_str("keep_all"),
            };
        }
        match self {
            Self::Seconds(n) => ser.serialize_some(n),
            Self::KeepAll => ser.serialize_none(),
        }
    }
}

impl<'de> Deserialize<'de> for HistoryWindow {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        if de.is_human_readable() {
            #[derive(Deserialize)]
            #[serde(untagged)]
            enum Value {
                Seconds(u64),
                Name(String),
            }
            return match Value::deserialize(de)? {
                Value::Seconds(n) => Ok(Self::Seconds(n)),
                Value::Name(text) => text.parse().map_err(serde::de::Error::custom),
            };
        }
        Ok(Option::<u64>::deserialize(de)?.map_or(Self::KeepAll, Self::Seconds))
    }
}

pub const DEFAULT_MAX_SNAPSHOT_AGE_SECONDS: u64 = 600;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryOptions {
    pub window: Option<HistoryWindow>,
    pub max_snapshot_age_seconds: Option<u64>,
}

impl HistoryOptions {
    /// Each logged shard can now apply an independent window. Keep the
    /// topology argument for existing configuration callers.
    pub fn validate(self, _multiple_shards: bool) -> Result<(), &'static str> {
        if self.max_snapshot_age_seconds == Some(0) {
            return Err("maximum snapshot age must be positive");
        }
        if let Some(HistoryWindow::Seconds(n)) = self.window {
            if n > u64::MAX / 1_000_000 {
                return Err("history window overflows the microsecond clock");
            }
        }
        Ok(())
    }

    pub fn update(self, change: Self) -> Self {
        Self {
            window: change.window.or(self.window),
            max_snapshot_age_seconds: change
                .max_snapshot_age_seconds
                .or(self.max_snapshot_age_seconds),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryLimit {
    Window,
    KeepAll,
    OpenSnapshot,
    UnfinishedTransaction,
    ActiveTransaction,
    /// Retained for wire compatibility with the original single-shard setting.
    SeveralShards,
    Replica,
    Disabled,
    /// The last known write is already covered by this cutoff.
    CaughtUp,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HistoryStatus {
    pub cutoff: MakoTimestamp,
    pub window: HistoryWindow,
    pub max_snapshot_age_seconds: u64,
    pub oldest_snapshot: Option<MakoTimestamp>,
    pub oldest_snapshot_age_seconds: Option<u64>,
    pub open_snapshots: u64,
    pub oldest_unfinished: Option<MakoTimestamp>,
    pub held_by: HistoryLimit,
}
