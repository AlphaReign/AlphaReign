//! The filters a definition applies to a value it read from a page: cut it with a pattern,
//! replace parts, read a date, and so on.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde_yaml::Value as Yaml;

use crate::template::{Variables, render};

/// Replace every match of a pattern. The patterns are written for .NET, whose look-arounds
/// the `fancy-regex` crate reads; `$1` in the replacement is a group.
pub fn regex_replace(text: &str, pattern: &str, replacement: &str) -> String {
    match fancy_regex::Regex::new(pattern) {
        Ok(regex) => regex.replace_all(text, replacement).into_owned(),
        Err(_) => text.to_string(),
    }
}

fn regex_first(text: &str, pattern: &str) -> String {
    let Ok(regex) = fancy_regex::Regex::new(pattern) else { return String::new() };
    match regex.captures(text) {
        Ok(Some(found)) => found.get(1).or_else(|| found.get(0)).map(|m| m.as_str().to_string()).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Turn a .NET date layout such as `yyyy-MM-dd HH:mm:ss zzz` into the layout chrono reads.
fn chrono_layout(layout: &str) -> String {
    const TOKENS: &[(&str, &str)] = &[
        ("yyyy", "%Y"),
        ("yy", "%y"),
        ("MMMM", "%B"),
        ("MMM", "%b"),
        ("MM", "%m"),
        ("M", "%-m"),
        ("dddd", "%A"),
        ("ddd", "%a"),
        ("dd", "%d"),
        ("d", "%-d"),
        ("HH", "%H"),
        ("H", "%-H"),
        ("hh", "%I"),
        ("h", "%-I"),
        ("mm", "%M"),
        ("m", "%-M"),
        ("ss", "%S"),
        ("s", "%-S"),
        ("tt", "%p"),
        ("zzz", "%:z"),
        ("zz", "%#z"),
        ("z", "%#z"),
        ("Z", "%z"),
        // Go layouts, which some definitions use.
        ("2006", "%Y"),
        ("01", "%m"),
        ("02", "%d"),
        ("15", "%H"),
        ("04", "%M"),
        ("05", "%S"),
        ("Jan", "%b"),
        ("MST", "%Z"),
        ("-0700", "%z"),
        ("PM", "%p"),
    ];
    let mut out = String::new();
    let mut rest = layout;
    'outer: while !rest.is_empty() {
        if let Some(quoted) = rest.strip_prefix('\'')
            && let Some(end) = quoted.find('\'')
        {
            out.push_str(&quoted[..end]);
            rest = &quoted[end + 1..];
            continue;
        }
        for (token, replacement) in TOKENS {
            if rest.starts_with(token) {
                out.push_str(replacement);
                rest = &rest[token.len()..];
                continue 'outer;
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        if c == '%' {
            out.push_str("%%");
        } else {
            out.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Read a date written in `layout`. Returns seconds since 1970, as text, or the input when it cannot be read.
fn date_parse(text: &str, layout: &str) -> String {
    let text = text.trim();
    let layout = chrono_layout(layout);
    if let Ok(date) = DateTime::parse_from_str(text, &layout) {
        return date.timestamp().to_string();
    }
    if let Ok(date) = NaiveDateTime::parse_from_str(text, &layout) {
        return Utc.from_utc_datetime(&date).timestamp().to_string();
    }
    if let Ok(date) = NaiveDate::parse_from_str(text, &layout)
        && let Some(midnight) = date.and_hms_opt(0, 0, 0)
    {
        return Utc.from_utc_datetime(&midnight).timestamp().to_string();
    }
    text.to_string()
}

/// "3 hours ago", "2 days 4 hours ago", "1 year" to a time, as seconds since 1970.
pub fn time_ago(text: &str) -> Option<i64> {
    let lower = text.to_lowercase().replace(',', " ");
    let lower = lower.replace("ago", " ").replace("and", " ");
    if lower.contains("now") || lower.contains("just") {
        return Some(Utc::now().timestamp());
    }
    static PART: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(\d+(?:\.\d+)?)\s*([a-zа-я]+)").expect("pattern is valid"));
    let mut seconds = 0f64;
    let mut any = false;
    for found in PART.captures_iter(&lower) {
        let amount: f64 = found[1].parse().ok()?;
        let unit = &found[2];
        let scale = if unit.starts_with("sec") || unit == "s" {
            1.0
        } else if unit.starts_with("min") || unit == "m" {
            60.0
        } else if unit.starts_with('h') {
            3600.0
        } else if unit.starts_with('d') {
            86_400.0
        } else if unit.starts_with('w') {
            7.0 * 86_400.0
        } else if unit.starts_with("mo") {
            30.0 * 86_400.0
        } else if unit.starts_with('y') {
            365.0 * 86_400.0
        } else {
            return None;
        };
        seconds += amount * scale;
        any = true;
    }
    any.then(|| (Utc::now() - Duration::seconds(seconds as i64)).timestamp())
}

/// Read a date however it is written: seconds since 1970, "3 hours ago", "today 14:02",
/// or one of the usual date forms. Returns seconds since 1970.
pub fn fuzzy_time(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(number) = text.parse::<i64>() {
        // Seconds, or milliseconds when the number is that large.
        return Some(if number > 100_000_000_000 { number / 1000 } else { number });
    }
    if let Ok(date) = DateTime::parse_from_rfc2822(text).or_else(|_| DateTime::parse_from_rfc3339(text)) {
        return Some(date.timestamp());
    }
    let lower = text.to_lowercase();
    let today = Utc::now().date_naive();
    for (word, day) in [("today", today), ("yesterday", today - Duration::days(1))] {
        if let Some(rest) = lower.strip_prefix(word) {
            let time = rest.trim().trim_start_matches("at").trim();
            let clock = chrono::NaiveTime::parse_from_str(time, "%H:%M:%S")
                .or_else(|_| chrono::NaiveTime::parse_from_str(time, "%H:%M"))
                .unwrap_or_default();
            return Some(Utc.from_utc_datetime(&day.and_time(clock)).timestamp());
        }
    }
    if lower.contains("ago") || lower.ends_with("old") {
        return time_ago(&lower);
    }
    for layout in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%d-%m-%Y %H:%M:%S",
        "%d.%m.%Y %H:%M:%S",
        "%d.%m.%Y %H:%M",
        "%d/%m/%Y %H:%M:%S",
        "%m/%d/%Y %H:%M:%S",
        "%b %d %Y %H:%M:%S",
        "%d %b %Y %H:%M:%S",
        "%b %d, %Y %H:%M",
    ] {
        if let Ok(date) = NaiveDateTime::parse_from_str(text, layout) {
            return Some(Utc.from_utc_datetime(&date).timestamp());
        }
    }
    for layout in ["%Y-%m-%d", "%d-%m-%Y", "%d.%m.%Y", "%d/%m/%Y", "%b %d %Y", "%d %b %Y", "%B %d, %Y", "%b %d, %Y"] {
        if let Ok(date) = NaiveDate::parse_from_str(text, layout)
            && let Some(midnight) = date.and_hms_opt(0, 0, 0)
        {
            return Some(Utc.from_utc_datetime(&midnight).timestamp());
        }
    }
    time_ago(&lower)
}

fn html_decode(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#34;", "\"")
        .replace("&nbsp;", " ")
}

fn url_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        // "%41" is one byte written as two hex digits.
        let hex = (bytes[i] == b'%' && i + 3 <= bytes.len())
            .then(|| std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|pair| u8::from_str_radix(pair, 16).ok()))
            .flatten();
        match (bytes[i], hex) {
            (_, Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            (other, _) => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn url_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// The value of one parameter in the query part of an address.
fn query_string(address: &str, name: &str) -> String {
    let query = address.split_once('?').map(|(_, q)| q).unwrap_or(address);
    let query = query.split('#').next().unwrap_or(query);
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| url_decode(value))
        .unwrap_or_default()
}

fn arguments(filter: &Yaml, variables: &Variables) -> Vec<String> {
    let text = |value: &Yaml| -> String {
        match value {
            Yaml::String(s) => render(s, variables),
            Yaml::Number(n) => n.to_string(),
            Yaml::Bool(b) => b.to_string(),
            _ => String::new(),
        }
    };
    match filter.get("args") {
        Some(Yaml::Sequence(list)) => list.iter().map(text).collect(),
        Some(other) => vec![text(other)],
        None => vec![],
    }
}

/// Apply the filters of a definition to a value, one after the other.
pub fn apply(mut value: String, filters: Option<&Yaml>, variables: &Variables) -> String {
    let Some(Yaml::Sequence(list)) = filters else { return value };
    for filter in list {
        let name = filter.get("name").and_then(Yaml::as_str).unwrap_or_default();
        let args = arguments(filter, variables);
        let arg = |index: usize| args.get(index).map(String::as_str).unwrap_or("");
        value = match name {
            "querystring" => query_string(&value, arg(0)),
            "dateparse" | "timeparse" => date_parse(&value, arg(0)),
            "regexp" => regex_first(&value, arg(0)),
            "re_replace" => regex_replace(&value, arg(0), arg(1)),
            "split" => {
                let parts: Vec<&str> = value.split(arg(0)).collect();
                let index: i64 = arg(1).parse().unwrap_or(0);
                let at = if index < 0 { parts.len() as i64 + index } else { index };
                usize::try_from(at).ok().and_then(|at| parts.get(at)).map(|s| s.to_string()).unwrap_or_default()
            }
            "replace" => value.replace(arg(0), arg(1)),
            "trim" => match arg(0) {
                "" => value.trim().to_string(),
                cut => value.trim_matches(|c: char| cut.contains(c)).to_string(),
            },
            "prepend" => format!("{}{value}", arg(0)),
            "append" => format!("{value}{}", arg(0)),
            "tolower" => value.to_lowercase(),
            "toupper" => value.to_uppercase(),
            "urldecode" => url_decode(&value),
            "urlencode" => url_encode(&value),
            "htmldecode" => html_decode(&value),
            "htmlencode" => value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"),
            "timeago" | "reltime" => time_ago(&value).map(|t| t.to_string()).unwrap_or(value),
            "fuzzytime" => fuzzy_time(&value).map(|t| t.to_string()).unwrap_or(value),
            "validfilename" => value.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect(),
            "diacritics" => value,
            "jsonjoinarray" => match serde_json::from_str::<serde_json::Value>(&value) {
                Ok(serde_json::Value::Array(items)) => items
                    .iter()
                    .map(|i| i.as_str().map(str::to_string).unwrap_or_else(|| i.to_string()))
                    .collect::<Vec<_>>()
                    .join(arg(1)),
                _ => value,
            },
            // Filters that only help the definition's author, and ones AlphaReign does not know: the value passes.
            _ => value,
        };
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(value: &str, yaml: &str) -> String {
        let filters: Yaml = serde_yaml::from_str(yaml).unwrap();
        apply(value.to_string(), Some(&filters), &Variables::default())
    }

    #[test]
    fn the_common_filters() {
        assert_eq!(run("/view?id=42&x=1", "[{name: querystring, args: id}]"), "42");
        assert_eq!(run("Size: 1.4 GB", r#"[{name: regexp, args: "Size: (.+)"}]"#), "1.4 GB");
        assert_eq!(run("a  b", r#"[{name: re_replace, args: ["\\s+", " "]}]"#), "a b");
        assert_eq!(run("cat=5_2", r#"[{name: split, args: ["=", -1]}, {name: split, args: ["_", 0]}]"#), "5");
        assert_eq!(run("x", "[{name: prepend, args: 'a'}, {name: append, args: 'b'}, {name: toupper}]"), "AXB");
        assert_eq!(run("a%20b+c", "[{name: urldecode}]"), "a b c");
        assert_eq!(run("Tom &amp; Jerry", "[{name: htmldecode}]"), "Tom & Jerry");
    }

    #[test]
    fn dates_in_the_layouts_definitions_use() {
        assert_eq!(
            run("2024-01-24 09:39 -00:00", r#"[{name: dateparse, args: "yyyy-MM-dd HH:mm zzz"}]"#),
            "1706089140"
        );
        assert_eq!(run("24/01/2024", r#"[{name: dateparse, args: "dd/MM/yyyy"}]"#), "1706054400");
        assert_eq!(run("Jan 24 2024", r#"[{name: dateparse, args: "MMM d yyyy"}]"#), "1706054400");
        assert_eq!(fuzzy_time("1706089140"), Some(1706089140));
        assert_eq!(fuzzy_time("2024-01-24 09:39:00"), Some(1706089140));
        let hour_ago = time_ago("1 hour ago").unwrap();
        assert!((Utc::now().timestamp() - hour_ago - 3600).abs() < 5);
        assert!(fuzzy_time("2 days 3 hours ago").is_some());
        assert_eq!(fuzzy_time("not a date"), None);
    }
}
