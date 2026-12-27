//! Observe registered fail points. A fresh server starts with zero entries.
//! Only an opt-in test profile can advance supported counters.
use super::*;
use std::{sync::OnceLock, time::Duration};

fn known(name: &[u8], router: bool) -> bool {
    // The member and mongos link different registries. The fixture contains
    // the union of names accepted by the pinned stock binaries.
    static NAMES: OnceLock<Vec<(&str, &str)>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        include_str!("fail_points.txt")
            .lines()
            .map(|line| line.split_once(' ').expect("name and profile"))
            .collect()
    });
    names
        .binary_search_by(|(key, _)| key.as_bytes().cmp(name))
        .is_ok_and(|i| {
            matches!(
                (names[i].1, router),
                ("both", _) | ("member", false) | ("router", true)
            )
        })
}

fn parse<'a>(fields: &'a Fields<'_>, name: &str) -> Result<(&'a [u8], i64)> {
    let mut seen = HashSet::new();
    let mut count = None;
    let mut has_time = false;
    for field in fields.0.iter().skip(1) {
        let key = field.name.as_str();
        if matches!(key, Some("timesEntered" | "maxTimeMS")) {
            if field.is_null() {
                continue;
            }
            let value = field.value.as_ref();
            let n = crate::key::numeric_i64(value)?.ok_or_else(|| {
                wrong_types(
                    &format!("{name}.{}", field.name),
                    value,
                    "int, double, long, decimal",
                )
            })?;
            field.check_duplicate(&mut seen, name)?;
            if key == Some("maxTimeMS") {
                has_time = true;
            } else {
                count = Some(n);
            }
        } else if !key.is_some_and(|k| request_metadata::FIELDS.contains(&k)) {
            // This IDL type accepts additional fields but checks uniqueness.
            field.check_duplicate(&mut seen, name)?;
        }
    }
    if !has_time {
        return Err(missing("waitForFailPoint.maxTimeMS"));
    }
    let count = count.ok_or_else(|| missing("waitForFailPoint.timesEntered"))?;
    let first = &fields.0[0];
    let path = "waitForFailPoint.waitForFailPoint";
    if first.is_null() {
        return Err(missing(path));
    }
    let point = first
        .value
        .as_string_bytes()
        .ok_or_else(|| wrong_type(path, &first.value, "string"))?;
    Ok((point, count))
}

pub(super) fn execute(
    entry: &Command,
    command: &Document,
    raw: Option<&[u8]>,
    enabled: Option<&test_commands::Control>,
) -> Result<Document> {
    let request = Request::parse(command, raw, entry.name, false)?;
    let (point, count) = parse(&request.fields, entry.name)?;
    if request.help_requested()? {
        return Ok(doc! {"help":format!("help for: {} {}",entry.name,entry.help),"ok":1.0});
    }
    let router = crate::router::active();
    if router {
        crate::router::metadata::check_top_level(&request.fields)?;
        crate::write_concern::parse(command)?;
    }
    let deadline = request.options(!router)?;
    if router {
        if request.metadata.database == b"local" {
            return Err(crate::router::local_error());
        }
        request.require_admin()?;
    }
    if !known(point, router) {
        let mut message = point.to_vec();
        message.extend_from_slice(b" not found");
        return Err(Error::from_bytes(266, "FailPointSetFailed", message));
    }
    let active = enabled.and_then(|control| control.counter(point));
    if count <= 0 || active.is_some_and(|control| control.reached(count)) {
        return Ok(doc! {"ok":1.0});
    }
    crate::operation::set_deadline(deadline);
    // A zero timeout is an unbounded wait. Release the worker on killOp,
    // shutdown or socket close even when the client supplied no deadline.
    loop {
        crate::operation::check_wait()?;
        crate::read_metadata::check_deadline(deadline)?;
        let interval = Duration::from_millis(20);
        let delay = deadline.map_or(interval, |time| {
            time.saturating_duration_since(std::time::Instant::now())
                .min(interval)
        });
        if let Some(control) = active {
            if control.wait(count, delay)? {
                return Ok(doc! {"ok": 1.0});
            }
        } else {
            std::thread::sleep(delay);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fail_point_registration_is_sorted_and_profile_specific() {
        let mut last = "";
        let mut counts = [0, 0];
        for line in include_str!("fail_points.txt").lines() {
            let (point, profile) = line.split_once(' ').unwrap();
            assert!(point > last);
            last = point;
            for (n, router) in [false, true].into_iter().enumerate() {
                let present = known(point.as_bytes(), router);
                assert_eq!(
                    present,
                    profile == "both" || profile == if router { "router" } else { "member" }
                );
                counts[n] += usize::from(present);
            }
        }
        assert_eq!(counts, [918, 258]);
        assert!(!known(b"unregistered", false));
        assert!(!known(b"unregistered", true));
    }
}
