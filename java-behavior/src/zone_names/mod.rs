// Clean-room unit 11: display names of time zones.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/zone_names.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 11.

#![forbid(unsafe_code)]
use std::fmt::Write;
struct Zone(&'static str, [&'static str; 2], &'static [(i64, i32)]);
include!("table.rs");
fn find(id: &str) -> Option<&'static Zone> {
    TABLE
        .binary_search_by_key(&id, |z| z.0)
        .ok()
        .map(|i| &TABLE[i])
}

// Rule 2, Z2. Static storage solely for the borrowed return type.
const fn spell(mut m: usize) -> [u8; 9] {
    let sign = if m >= 1440 { b'-' } else { b'+' };
    m %= 1440;
    [
        b'G',
        b'M',
        b'T',
        sign,
        b'0' + (m / 600) as u8,
        b'0' + (m / 60 % 10) as u8,
        b':',
        b'0' + (m % 60 / 10) as u8,
        b'0' + (m % 10) as u8,
    ]
}
static LABELS: [[u8; 9]; 2880] = {
    let mut a = [[0; 9]; 2880];
    let mut i = 0;
    while i < 2880 {
        a[i] = spell(i);
        i += 1;
    }
    a
};
fn custom(id: &str) -> Option<(&'static str, i32)> {
    let tail = id.strip_prefix("GMT")?;
    let neg = tail.starts_with('-');
    let digits = tail.strip_prefix(['+', '-'])?;
    let value = |s: &str| {
        if !s.is_empty() && s.bytes().all(|x| x.is_ascii_digit()) {
            s.parse::<usize>().ok()
        } else {
            None
        }
    };
    let (h, m) = if let Some((a, b)) = digits.split_once(':') {
        if a.len() > 2 || b.len() != 2 {
            return None;
        }
        (value(a)?, value(b)?)
    } else {
        let n = value(digits)?;
        if digits.len() > 2 {
            (n / 100, n % 100)
        } else {
            (n, 0)
        }
    };
    if h >= 24 || m >= 60 {
        return None;
    }
    let minutes = h * 60 + m;
    Some((
        std::str::from_utf8(&LABELS[minutes + 1440 * neg as usize]).ok()?,
        minutes as i32 * if neg { -60000 } else { 60000 },
    ))
}
pub fn abbreviation(zone_id: &str, daylight: bool) -> Option<&'static str> {
    find(zone_id)
        .map(|z| z.1[daylight as usize])
        .or_else(|| custom(zone_id).map(|x| x.0))
}
pub fn offset_at(zone_id: &str, epoch_millis: i64) -> Option<(i32, bool)> {
    // Rule 1, Z1
    if let Some(z) = find(zone_id) {
        if !(-2208988800000..4133980800000).contains(&epoch_millis) {
            return None;
        }
        let i = z.2.partition_point(|p| p.0 <= epoch_millis);
        let p = z.2.get(i.checked_sub(1)?)?.1;
        Some((p >> 1, p & 1 == 1))
    } else {
        custom(zone_id).map(|x| (x.1, false))
    }
}
pub fn default_zone_id(
    tz: Option<&str>,
    system_zone: Option<&str>,
    user_timezone: Option<&str>,
) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    default_zone_at(tz, system_zone, user_timezone, now)
}
pub fn default_zone_at(
    tz: Option<&str>,
    system_zone: Option<&str>,
    user_timezone: Option<&str>,
    now: i64,
) -> String {
    // Rule 3, Z3
    let raw = tz
        .filter(|v| !v.is_empty())
        .or(system_zone)
        .unwrap_or("Etc/UTC");
    let clean = raw.strip_prefix(':').unwrap_or(raw);
    let clean = clean.strip_prefix("posix/").unwrap_or(clean);
    let id = user_timezone.filter(|v| !v.is_empty()).unwrap_or(clean);
    if find(id).is_some() {
        return id.to_owned();
    }
    if let Some((s, _)) = custom(id) {
        return s.to_owned();
    }
    let mut d = offset_at(clean, now).unwrap_or_default().0 / 60000;
    if custom(clean).is_some() {
        d = -d;
    }
    if d == 0 || raw.starts_with("posix/") {
        return "GMT".into();
    }
    let m = d.abs();
    format!(
        "GMT{}{:02}:{:02}",
        if d < 0 { '-' } else { '+' },
        m / 60,
        m % 60
    )
}
fn feb(y: i32) -> i64 {
    if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) {
        29
    } else {
        28
    }
}
fn days(y: i32) -> i64 {
    337 + feb(y)
}
pub fn date_to_string(epoch_millis: i64, zone_id: &str, out: &mut String) {
    // Rule 4, Z2/Z4. Replace contents. Outside supported dates return an empty string.
    out.clear();
    if !(-2208988800000..4133980800000).contains(&epoch_millis) {
        return;
    }
    let (offset, dst) = offset_at(zone_id, epoch_millis).unwrap_or_default();
    let zone = abbreviation(zone_id, dst).unwrap_or("GMT");
    let sec = (epoch_millis + offset as i64).div_euclid(1000);
    let mut day = sec.div_euclid(86400);
    let clock = sec.rem_euclid(86400);
    let dow = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][day.rem_euclid(7) as usize];
    let mut year = 1970;
    while day < 0 {
        year -= 1;
        day += days(year);
    }
    while day >= days(year) {
        day -= days(year);
        year += 1;
    }
    for (name, count) in [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .into_iter()
    .zip([31, feb(year), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31])
    {
        if day < count {
            let _ = write!(
                out,
                "{dow} {name} {:02} {:02}:{:02}:{:02} {zone} {year}",
                day + 1,
                clock / 3600,
                clock / 60 % 60,
                clock % 60
            );
            break;
        }
        day -= count;
    }
}
