//! A small scanner for the regular XML that indexers and NZB files use.
//!
//! These documents have a fixed, flat shape, so finding tags by name and reading
//! their attributes and text is enough. It is not a general XML parser.

/// Turn the five named XML entities and numeric references back into characters.
pub fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find(';').filter(|end| *end <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let replacement = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match replacement {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The value of attribute `name` in the text of one opening tag.
pub fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(at) = rest.find(name) {
        let before_ok = rest[..at].chars().next_back().is_none_or(|c| c.is_whitespace());
        let after = rest[at + name.len()..].trim_start();
        if before_ok && let Some(value) = after.strip_prefix('=') {
            let value = value.trim_start();
            let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'')?;
            let end = value[1..].find(quote)?;
            return Some(unescape(&value[1..1 + end]));
        }
        rest = &rest[at + name.len()..];
    }
    None
}

/// Every opening tag called `name` in `xml`, as (text inside the angle brackets, offset after the tag).
pub fn opening_tags<'a>(xml: &'a str, name: &'a str) -> impl Iterator<Item = (&'a str, usize)> + 'a {
    let needle = format!("<{name}");
    let mut from = 0;
    std::iter::from_fn(move || {
        loop {
            let at = from + xml[from..].find(&needle)?;
            let after_name = at + needle.len();
            from = after_name;
            // "<item" must not match "<itemfoo".
            if !xml[after_name..].starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/') {
                continue;
            }
            let end = after_name + xml[after_name..].find('>')?;
            from = end + 1;
            return Some((&xml[after_name..end], end + 1));
        }
    })
}

/// The text of the first child tag called `name`, with CDATA and entities resolved.
pub fn child_text(xml: &str, name: &str) -> Option<String> {
    let (tag, start) = opening_tags(xml, name).next()?;
    if tag.ends_with('/') {
        return Some(String::new());
    }
    let end = start + xml[start..].find(&format!("</{name}>"))?;
    let raw = xml[start..end].trim();
    Some(match raw.strip_prefix("<![CDATA[").and_then(|r| r.strip_suffix("]]>")) {
        Some(cdata) => cdata.to_string(),
        None => unescape(raw),
    })
}
