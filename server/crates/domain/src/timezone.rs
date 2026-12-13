// SPDX-License-Identifier: AGPL-3.0-or-later
//! One bundled IANA database for API, scheduling and workers, independent of host tzdata.
//! Chrono still owns persisted instants and the SQLx, GraphQL and cron boundaries.

use std::{
  collections::BTreeMap,
  fmt,
  str::FromStr,
  sync::{LazyLock, OnceLock},
};

use chrono::{DateTime, Duration, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone};
use jiff::{
  Timestamp,
  tz::{AmbiguousOffset, AmbiguousTimestamp, TimeZone as Rules, TimeZoneDatabase, TimeZoneOffsetInfo},
};

// Lookup must be case-sensitive, preserve aliases and exclude IANA's "Factory"
// placeholder. Intern only names in the bundle, never arbitrary client strings.
static ZONES: LazyLock<BTreeMap<String, OnceLock<Option<Rules>>>> = LazyLock::new(|| {
  TimeZoneDatabase::bundled()
    .available()
    .filter(|name| name.as_str() != "Factory")
    .map(|name| (name.as_str().to_owned(), OnceLock::new()))
    .collect()
});

#[derive(Clone, Copy, Debug, Eq)]
pub struct IanaZone(&'static Rules);

// Jiff can compare geographic aliases as equal. Persisted plan identity
// includes the exact TZID, even when two names currently share all rules.
impl PartialEq for IanaZone {
  fn eq(&self, other: &Self) -> bool {
    self.name() == other.name()
  }
}

impl FromStr for IanaZone {
  type Err = &'static str;

  fn from_str(name: &str) -> Result<Self, Self::Err> {
    ZONES
      .get(name)
      .and_then(|slot| slot.get_or_init(|| TimeZoneDatabase::bundled().get(name).ok()).as_ref())
      .map(Self)
      .ok_or("unknown IANA time zone")
  }
}

impl fmt::Display for IanaZone {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.name())
  }
}

impl IanaZone {
  pub const UTC: Self = {
    static UTC: Rules = Rules::UTC;
    Self(&UTC)
  };

  pub fn name(self) -> &'static str {
    self.0.iana_name().expect("only named zones and UTC are admitted")
  }

  /// Same ordering and spelling as the identifiers accepted by the server.
  pub fn names() -> impl Iterator<Item = &'static str> {
    ZONES.keys().map(String::as_str)
  }

  fn resolve(self, local: NaiveDateTime) -> Option<AmbiguousTimestamp> {
    // Use UTC here only to transfer civil fields. IANA transitions are at
    // whole seconds and Chrono retains the original fractional part.
    let fields = Rules::UTC.to_datetime(Timestamp::from_second(local.and_utc().timestamp()).ok()?);
    Some(self.0.to_ambiguous_timestamp(fields))
  }

  /// First valid wall time after a gap, e.g. for midnight admission or inclusive UNTIL.
  pub fn gap_end(self, local: NaiveDateTime) -> Option<DateTime<Self>> {
    let candidate = self.resolve(local)?;
    if !matches!(candidate.offset(), AmbiguousOffset::Gap { .. }) {
      return None;
    }
    let transition = self.0.following(candidate.earlier().ok()?).next()?;
    Some(DateTime::from_timestamp(transition.timestamp().as_second(), 0)?.with_timezone(&self))
  }

  /// Relative schedules advance by the actual transition width, including skipped dates.
  pub fn gap_width(self, local: NaiveDateTime) -> Option<Duration> {
    let AmbiguousOffset::Gap { before, after } = self.resolve(local)?.offset() else {
      return None;
    };
    Some(Duration::seconds(i64::from(after.seconds() - before.seconds())))
  }

  fn at(self, instant: Timestamp) -> ZoneOffset {
    ZoneOffset(self, self.0.to_offset_info(instant))
  }
}

#[derive(Clone, Debug)]
pub struct ZoneOffset(IanaZone, TimeZoneOffsetInfo<'static>);

impl Offset for ZoneOffset {
  fn fix(&self) -> FixedOffset {
    FixedOffset::east_opt(self.1.offset().seconds()).expect("IANA offsets are less than one day")
  }
}

impl fmt::Display for ZoneOffset {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.1.abbreviation())
  }
}

impl TimeZone for IanaZone {
  type Offset = ZoneOffset;

  fn from_offset(offset: &Self::Offset) -> Self {
    offset.0
  }

  fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<Self::Offset> {
    let midnight = local.and_time(NaiveTime::MIN);
    self
      .offset_from_local_datetime(&midnight)
      .earliest()
      .or_else(|| {
        self
          .gap_end(midnight)
          .filter(|end| end.date_naive() == *local)
          .map(|end| end.offset().clone())
      })
      .map_or(LocalResult::None, LocalResult::Single)
  }

  fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<Self::Offset> {
    // A wall time or its UTC equivalent can exceed Jiff's range (including
    // part of year 9999). Use the same edge offset as the UTC projection.
    let edge = || LocalResult::Single(self.offset_from_utc_datetime(local));
    let Some(candidate) = self.resolve(*local) else {
      return edge();
    };
    match candidate.offset() {
      AmbiguousOffset::Gap { .. } => LocalResult::None,
      AmbiguousOffset::Fold { .. } => match (candidate.earlier(), candidate.later()) {
        (Ok(first), Ok(second)) => LocalResult::Ambiguous(self.at(first), self.at(second)),
        _ => edge(),
      },
      AmbiguousOffset::Unambiguous { .. } => match candidate.unambiguous() {
        Ok(instant) => LocalResult::Single(self.at(instant)),
        Err(_) => edge(),
      },
    }
  }

  fn offset_from_utc_date(&self, utc: &NaiveDate) -> Self::Offset {
    self.offset_from_utc_datetime(&utc.and_time(NaiveTime::MIN))
  }

  fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Self::Offset {
    // Chrono's UTC projection is infallible even outside Jiff's civil range.
    // Extend the edge offset there, never change the underlying instant.
    let seconds = utc.and_utc().timestamp();
    self.at(Timestamp::from_second(seconds).unwrap_or(if seconds < 0 { Timestamp::MIN } else { Timestamp::MAX }))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::scheduling::AdmissionZone;

  #[test]
  fn schedule_zone_ids_round_trip_without_canonicalizing_persisted_aliases() {
    assert_eq!("UTC".parse::<IanaZone>().unwrap(), IanaZone::UTC);
    assert_ne!(
      "US/Eastern".parse::<IanaZone>().unwrap(),
      "America/New_York".parse::<IanaZone>().unwrap()
    );
    for name in IanaZone::names() {
      let zone = AdmissionZone::try_from(name.to_owned()).unwrap();
      assert_eq!(String::from(zone), name);
    }
    for invalid in ["us/eastern", "Factory", "Etc/Unknown", "+02:00"] {
      assert!(invalid.parse::<IanaZone>().is_err());
    }
  }

  #[test]
  fn extreme_deadlines_and_leap_seconds_do_not_become_clock_gaps() {
    for name in ["UTC", "Etc/UTC", "America/New_York", "Pacific/Kiritimati"] {
      let zone = name.parse::<IanaZone>().unwrap();
      for instant in ["9999-12-31T12:00:00Z", "2016-12-31T23:59:60.500Z"] {
        let utc = instant.parse::<DateTime<chrono::Utc>>().unwrap();
        let local = utc.with_timezone(&zone).naive_local();
        assert_eq!(
          zone.from_local_datetime(&local).single().unwrap().naive_utc(),
          utc.naive_utc()
        );
      }
    }
  }
}
