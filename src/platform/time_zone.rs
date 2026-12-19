//! Resolve the host time zone for local calendar operations.

use jiff::tz::TimeZone;

#[cfg(not(unix))]
pub(crate) fn system() -> TimeZone {
    TimeZone::system()
}

#[cfg(unix)]
pub(crate) fn system() -> TimeZone {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    // File listings convert many timestamps in a tight loop. Use the same
    // five-minute refresh interval as Jiff so long-lived shells pick up
    // changes to the system clock zone without reopening a file per row.
    thread_local! {
        static ZONE: RefCell<Option<(Instant, TimeZone)>> = const { RefCell::new(None) };
    }
    ZONE.with_borrow_mut(|cache| {
        if let Some((loaded, zone)) = cache
            && loaded.elapsed() < Duration::from_secs(300)
        {
            return zone.clone();
        }
        let zone = read_zone().unwrap_or_else(TimeZone::system);
        *cache = Some((Instant::now(), zone.clone()));
        zone
    })
}

#[cfg(unix)]
fn read_zone() -> Option<TimeZone> {
    use std::path::{Component, Path};

    // Jiff normally indexes the entire zoneinfo tree to find an IANA
    // name. CMD only needs local wall time, so read the selected TZif
    // file directly. Leave POSIX rules and custom databases to Jiff.
    if std::env::var_os("TZDIR").is_some() {
        return None;
    }
    let path = match std::env::var_os("TZ") {
        None => Path::new("/etc/localtime").to_owned(),
        Some(name) => {
            let name = Path::new(&name);
            if name.as_os_str().is_empty()
                || !name
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
            {
                return None;
            }
            Path::new("/usr/share/zoneinfo").join(name)
        }
    };
    TimeZone::tzif("local", &std::fs::read(path).ok()?).ok()
}
