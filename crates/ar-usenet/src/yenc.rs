//! yEnc: the encoding binary posts use on Usenet.
//!
//! Each article body holds one part of a file: a `=ybegin` line, for multi-part
//! files a `=ypart` line with the byte range, the encoded data, and a `=yend`
//! line with the size and CRC32 of the part.

use crate::UsenetError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// File name from the `=ybegin` line.
    pub name: String,
    /// Size of the whole file.
    pub file_size: u64,
    /// Offset of this part in the file (0 for a single-part file).
    pub offset: u64,
    pub data: Vec<u8>,
    /// Whether the CRC32 in `=yend` matched the decoded data. `None` when the poster gave none.
    pub crc_ok: Option<bool>,
}

fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=");
    let mut rest = line;
    loop {
        let at = rest.find(&needle)?;
        let boundary = at == 0 || rest.as_bytes()[at - 1] == b' ';
        let value = &rest[at + needle.len()..];
        if boundary {
            // `name` is last on its line and may hold spaces; other values end at a space.
            return Some(if key == "name" { value.trim() } else { value.split(' ').next().unwrap_or("") });
        }
        rest = value;
    }
}

fn number(line: &str, key: &str) -> Option<u64> {
    field(line, key)?.parse().ok()
}

/// Decode one article body (after NNTP dot-unstuffing).
pub fn decode(body: &[u8]) -> Result<Part, UsenetError> {
    let bad = |why: &str| UsenetError::BadArticle(why.to_string());
    let mut lines = body.split(|b| *b == b'\n').map(|line| line.strip_suffix(b"\r").unwrap_or(line));

    // Posts may start with blank or text lines before the yEnc header.
    let begin =
        lines.by_ref().find(|line| line.starts_with(b"=ybegin ")).ok_or_else(|| bad("there is no =ybegin line"))?;
    let begin = String::from_utf8_lossy(begin).into_owned();
    let name = field(&begin, "name").unwrap_or("").to_string();
    let file_size = number(&begin, "size").ok_or_else(|| bad("=ybegin has no size"))?;
    let multipart = field(&begin, "part").is_some();

    let mut offset = 0u64;
    let mut expected_len = file_size;
    let mut data: Vec<u8> = Vec::with_capacity(body.len());
    let mut end_line: Option<String> = None;

    for line in lines {
        if line.starts_with(b"=ypart ") {
            let part = String::from_utf8_lossy(line);
            let first = number(&part, "begin").ok_or_else(|| bad("=ypart has no begin"))?;
            let last = number(&part, "end").ok_or_else(|| bad("=ypart has no end"))?;
            if first == 0 || last < first || last > file_size {
                return Err(bad("=ypart has an impossible byte range"));
            }
            offset = first - 1;
            expected_len = last - first + 1;
            continue;
        }
        if line.starts_with(b"=yend") {
            end_line = Some(String::from_utf8_lossy(line).into_owned());
            break;
        }
        let mut bytes = line.iter();
        while let Some(&byte) = bytes.next() {
            if byte == b'=' {
                // An escaped byte: the next one is shifted by a further 64.
                let Some(&escaped) = bytes.next() else { break };
                data.push(escaped.wrapping_sub(64).wrapping_sub(42));
            } else {
                data.push(byte.wrapping_sub(42));
            }
        }
    }

    let end = end_line.ok_or_else(|| bad("the article ends before =yend"))?;
    if number(&end, "size").is_some_and(|size| size != data.len() as u64) || data.len() as u64 != expected_len {
        return Err(bad("the decoded size does not match the header"));
    }
    let crc_field = if multipart { "pcrc32" } else { "crc32" };
    let crc_ok = field(&end, crc_field)
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .map(|expected| crc32fast::hash(&data) == expected);
    Ok(Part { name, file_size, offset, data, crc_ok })
}

/// Encode one part of a file as an article body. Used by tests and the fake news server.
pub fn encode(name: &str, file_size: u64, part: u32, total_parts: u32, offset: u64, data: &[u8]) -> Vec<u8> {
    const LINE: usize = 128;
    let mut out = Vec::with_capacity(data.len() + data.len() / 50 + 256);
    out.extend_from_slice(
        format!("=ybegin part={part} total={total_parts} line={LINE} size={file_size} name={name}\r\n").as_bytes(),
    );
    out.extend_from_slice(format!("=ypart begin={} end={}\r\n", offset + 1, offset + data.len() as u64).as_bytes());
    let mut column = 0;
    for &byte in data {
        let encoded = byte.wrapping_add(42);
        let line_edge = column == 0 || column == LINE - 1;
        // NUL, LF, CR and '=' are always escaped; TAB, space and '.' only where they could be misread.
        let critical =
            matches!(encoded, 0 | b'\n' | b'\r' | b'=') || (line_edge && matches!(encoded, b'\t' | b' ' | b'.'));
        if critical {
            out.push(b'=');
            out.push(encoded.wrapping_add(64));
            column += 2;
        } else {
            out.push(encoded);
            column += 1;
        }
        if column >= LINE {
            out.extend_from_slice(b"\r\n");
            column = 0;
        }
    }
    if column > 0 {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(
        format!("=yend size={} part={part} pcrc32={:08x}\r\n", data.len(), crc32fast::hash(data)).as_bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(len: usize, seed: u8) -> Vec<u8> {
        // Every byte value appears, so every escape rule is exercised.
        (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
    }

    #[test]
    fn a_part_survives_encoding_and_decoding() {
        let data = bytes(10_000, 7);
        let body = encode("movie part.rar", 30_000, 2, 3, 10_000, &data);
        let part = decode(&body).unwrap();
        assert_eq!((part.name.as_str(), part.file_size, part.offset), ("movie part.rar", 30_000, 10_000));
        assert_eq!(part.data, data);
        assert_eq!(part.crc_ok, Some(true));
    }

    #[test]
    fn damage_is_noticed() {
        let data = bytes(2_000, 3);
        let mut body = encode("f.bin", 2_000, 1, 1, 0, &data);
        // Flip one data byte in the middle: the size still fits but the CRC does not.
        let at = body.len() / 2;
        body[at] = if body[at] == b'A' { b'B' } else { b'A' };
        match decode(&body) {
            Ok(part) => assert_eq!(part.crc_ok, Some(false)),
            Err(e) => assert!(e.to_string().contains("size")),
        }
        // A body cut off before =yend is an error.
        let cut = &encode("f.bin", 2_000, 1, 1, 0, &data)[..500];
        assert!(decode(cut).is_err());
        assert!(decode(b"just text\r\n").is_err());
    }

    #[test]
    fn a_single_part_post_without_ypart() {
        let body = b"=ybegin line=128 size=5 name=hi.txt\r\n\x92\x8f\x96\x96\x99\r\n=yend size=5 crc32=3610a686\r\n";
        let part = decode(body).unwrap();
        assert_eq!(part.data, b"hello");
        assert_eq!((part.offset, part.crc_ok), (0, Some(true)));
    }
}
