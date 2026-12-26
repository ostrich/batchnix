//! Low free space mode waits before starting a file, outside the retry budget.

use std::{io, path::Path, time::Duration};

use super::transfer::Notice;
use crate::platform::{
    interrupt::Cancellation,
    space::{self, Space},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Floor {
    Bytes(u64),
    Percent(u64),
}

impl Floor {
    pub(super) fn parse(value: Option<&str>) -> Option<Self> {
        let Some(value) = value else {
            return Some(Self::Percent(10));
        };
        let digits = value.trim_end_matches(|ch: char| !ch.is_ascii_digit());
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let count = digits.parse::<u64>().ok()?;
        let unit = match &value[digits.len()..] {
            "%" => return Some(Self::Percent(count)),
            "" => 1,
            "k" | "K" => 1 << 10,
            "m" | "M" => 1 << 20,
            "g" | "G" => 1 << 30,
            _ => return None,
        };
        count.checked_mul(unit).map(Self::Bytes)
    }

    pub(super) fn wait(
        self,
        directory: &Path,
        size: u64,
        interrupt: Cancellation<'_>,
        report: &mut impl FnMut(Notice) -> io::Result<()>,
    ) -> io::Result<()> {
        self.poll(
            size,
            || space::query(directory),
            || interrupt.wait(Duration::from_secs(1)),
            report,
        )
    }

    fn poll(
        self,
        size: u64,
        mut query: impl FnMut() -> io::Result<Space>,
        mut wait: impl FnMut() -> io::Result<()>,
        report: &mut impl FnMut(Notice) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut paused = false;
        loop {
            let space = query()?;
            let floor = match self {
                Self::Bytes(bytes) => u128::from(bytes),
                Self::Percent(percent) => u128::from(space.total) * u128::from(percent) / 100,
            };
            // The old destination remains in place until the staged copy is
            // complete, so it cannot contribute to the available space.
            if u128::from(space.available) >= floor + u128::from(size) {
                if paused {
                    report(Notice::Resumed)?;
                }
                return Ok(());
            }
            if !paused {
                report(Notice::LowSpace)?;
                paused = true;
            }
            wait()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_full_file_and_floor_and_reports_each_transition_once() {
        let mut samples = [49, 30, 50].into_iter();
        let mut events = Vec::new();
        let mut waits = 0;
        Floor::parse(None)
            .unwrap()
            .poll(
                40,
                || {
                    Ok(Space {
                        available: samples.next().unwrap(),
                        total: 100,
                    })
                },
                || {
                    waits += 1;
                    Ok(())
                },
                &mut |event| {
                    events.push(event);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(waits, 2);
        assert!(matches!(events[..], [Notice::LowSpace, Notice::Resumed]));
    }

    #[test]
    fn floor_units_and_interruption() {
        assert_eq!(Floor::parse(Some("5K")), Some(Floor::Bytes(5120)));
        assert_eq!(Floor::parse(Some("1m")), Some(Floor::Bytes(1 << 20)));
        assert_eq!(Floor::parse(Some("3G")), Some(Floor::Bytes(3 << 30)));
        assert_eq!(Floor::parse(Some("0%")), Some(Floor::Percent(0)));
        assert_eq!(Floor::parse(Some("18446744073709551615k")), None);
        let error = Floor::Bytes(u64::MAX)
            .poll(
                1,
                || {
                    Ok(Space {
                        available: u64::MAX,
                        total: u64::MAX,
                    })
                },
                || Err(io::ErrorKind::Interrupted.into()),
                &mut |_| Ok(()),
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    }
}
