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
    let bytes = tag.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'/' || bytes[i] == b'>' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
            && bytes[i] != b'>'
        {
            i += 1;
        }
        let attr_name = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        if quote == b'"' || quote == b'\'' {
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            if i >= bytes.len() {
                return None;
            }
            if attr_name == name {
                return Some(unescape(&tag[val_start..i]));
            }
            i += 1;
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            if attr_name == name {
                return Some(unescape(&tag[val_start..i]));
            }
        }
    }
    None
}

fn find_tag_close(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, b) in s.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(idx),
            None => {}
        }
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
            let end = after_name + find_tag_close(&xml[after_name..])?;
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
