// SPDX-License-Identifier: GPL-2.0
//! How the last computer that wrote to a filesystem left it, and what is said
//! of one that was not removed safely.

use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Left {
    #[default]
    ShutDown,
    /// Not shut down: what was not flushed is gone, and nothing says what it was.
    InUse,
    /// Besides, the newest flush is not whole: the state before it is what is read.
    CutOff,
}

/// The end of a filesystem's last use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LastUse {
    left: Left,
    /// When the state that is read was written, if that can be right: seconds since 1970.
    state: Option<u64>,
}

/// 2015-01-01, before which there was no bcachefs: a clock that was not set.
const TOO_OLD: u64 = 1_420_070_400;

const DAY: u64 = 86400;

impl LastUse {
    /// @written is the time of the newest journal entry that is used, 0 if it has none.
    pub fn new(left: Left, written: u64) -> Self {
        LastUse::at(left, written, now())
    }

    fn at(left: Left, written: u64, now: u64) -> Self {
        LastUse {
            left,
            state: (TOO_OLD..=now).contains(&written).then_some(written),
        }
    }

    /// What is said of a filesystem that was not shut down; no error, as it is no
    /// damage. Nothing is called unaffected unless all that was read is good (@whole).
    /// Nor is all that was saved by then: a computer writes it later, nobody can tell when.
    pub fn note(self, whole: bool) -> Option<String> {
        let last = match self.left {
            Left::ShutDown => return None,
            Left::InUse => "may be lost",
            Left::CutOff => "were cut off and are lost",
        };
        let rest = match self.state {
            _ if !whole => String::new(),
            Some(time) => format!(
                " The state of {} is shown. Everything that was on it then and was not changed \
                 since is not affected. Newer or changed files may be missing, empty or cut off.",
                shown(time)
            ),
            None => {
                format!(" The last changes {last}; what was saved before them is not affected.")
            }
        };
        Some(format!("note: This disk was not removed safely.{rest}"))
    }

    /// The same for the last words of an export.
    pub fn in_short(self) -> Option<String> {
        if self.left == Left::ShutDown {
            return None;
        }
        let state = self.state.map_or(String::new(), |time| {
            format!(" this is the state of {},", shown(time))
        });
        Some(format!(
            "This disk was not removed safely:{state} newer or changed files may be missing"
        ))
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// @time as UTC. Local time needs a call that no safe code we have makes.
fn shown(time: u64) -> String {
    let (year, month, day) = date(time / DAY);
    let minutes = time % DAY / 60;
    format!(
        "{:02}:{:02} UTC on {year}-{month:02}-{day:02}",
        minutes / 60,
        minutes % 60
    )
}

/// Year, month and day of the @days-th day after 1970-01-01, as `fs/`'s own
/// `DateTime` has them, which is private: years begin in March, so that a leap
/// day is a year's last, and 400 years have 146097 days.
fn date(days: u64) -> (u64, u64, u64) {
    let since = days + 719_468; // 0000-03-01
    let day = since % 146_097;
    let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153; // March is 0
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    (since / 146_097 * 400 + year + next, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-25 14:05:09 UTC.
    const TIME: u64 = 1_798_207_509;

    #[test]
    fn a_time_is_used_only_if_it_can_be_right() {
        for (time, want) in [
            (TIME, true),
            (TIME + 1, false),
            (TOO_OLD, true),
            (TOO_OLD - 1, false),
            (0, false),
            (u64::MAX, false),
        ] {
            let state = LastUse::at(Left::InUse, time, TIME).state;
            assert_eq!(state, want.then_some(time), "{time}");
        }
    }

    #[test]
    fn dates_are_right() {
        assert_eq!(shown(TIME), "14:05 UTC on 2026-12-25");
        for (days, want) in [
            (0, (1970, 1, 1)),
            (16_436, (2015, 1, 1)),
            (18_320, (2020, 2, 28)),
            (18_321, (2020, 2, 29)),
            (18_322, (2020, 3, 1)),
            (20_818, (2026, 12, 31)),
            (20_819, (2027, 1, 1)),
            (47_541, (2100, 3, 1)),
        ] {
            assert_eq!(date(days), want, "{days}");
        }
    }

    #[test]
    fn a_disk_not_removed_safely_is_a_note() {
        const CUT: &str = "note: This disk was not removed safely. The last changes were cut off \
                           and are lost; what was saved before them is not affected.";
        const MAY: &str = "note: This disk was not removed safely. The last changes may be lost; \
                           what was saved before them is not affected.";
        const TIMED: &str = "note: This disk was not removed safely. The state of 14:05 UTC on \
                             2026-12-25 is shown. Everything that was on it then and was not \
                             changed since is not affected. Newer or changed files may be \
                             missing, empty or cut off.";
        const DAMAGED: &str = "note: This disk was not removed safely.";
        for (left, time, whole, want) in [
            (Left::CutOff, 0, true, Some(CUT)),
            (Left::InUse, 0, true, Some(MAY)),
            (Left::CutOff, TIME, true, Some(TIMED)),
            (Left::InUse, TIME, true, Some(TIMED)),
            (Left::CutOff, 0, false, Some(DAMAGED)),
            (Left::InUse, TIME, false, Some(DAMAGED)),
            (Left::ShutDown, TIME, true, None),
            (Left::ShutDown, 0, false, None),
        ] {
            let said = LastUse::at(left, time, TIME).note(whole);
            assert_eq!(said.as_deref(), want, "{left:?} {time} {whole}");
        }
    }

    #[test]
    fn an_export_ends_with_it_in_one_line() {
        for (left, time, want) in [
            (Left::ShutDown, TIME, None),
            (
                Left::InUse,
                0,
                Some("This disk was not removed safely: newer or changed files may be missing"),
            ),
            (
                Left::CutOff,
                TIME,
                Some(
                    "This disk was not removed safely: this is the state of 14:05 UTC on \
                     2026-12-25, newer or changed files may be missing",
                ),
            ),
        ] {
            let said = LastUse::at(left, time, TIME).in_short();
            assert_eq!(said.as_deref(), want);
        }
    }
}
