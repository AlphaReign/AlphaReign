//! A look inside the first part of a RAR archive while the rest still downloads: does it
//! need a password, and what files does it hold? Only the headers are read.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// What the headers of an archive say.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Peek {
    /// The names, or some file, cannot be read without a password.
    pub encrypted: bool,
    /// The files in this part of the archive.
    pub names: Vec<String>,
}

const RAR4: &[u8] = b"Rar!\x1a\x07\x00";
const RAR5: &[u8] = b"Rar!\x1a\x07\x01\x00";
/// No more headers than this are read: the first part is enough to judge an archive.
const MOST_HEADERS: usize = 500;

/// Which part of a set a RAR file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Volume {
    /// An archive in one file.
    Alone,
    /// One of several, counted from 0, where it says which.
    Number(Option<u64>),
}

/// Whether a RAR file is a volume of several, by its own headers. `None` when it is not a RAR file, or its headers
/// cannot be read.
pub fn volume(path: &Path) -> Option<Volume> {
    let mut file = File::open(path).ok()?;
    let mut start = [0u8; 8];
    file.read_exact(&mut start).ok()?;
    if start == *RAR5 {
        // The checksum and the size of the archive header, then the header.
        let mut head = [0u8; 64];
        let got = file.read(&mut head).ok()?;
        let (head, mut at) = (&head[..got], 4);
        vint(head, &mut at)?;
        // With hidden names nothing is said.
        if vint(head, &mut at)? != 1 {
            return Some(Volume::Number(None));
        }
        if vint(head, &mut at)? & 1 != 0 {
            vint(head, &mut at)?;
        }
        let flags = vint(head, &mut at)?;
        return Some(match flags & 3 {
            0 | 2 => Volume::Alone,
            1 => Volume::Number(Some(0)),
            _ => Volume::Number(Some(vint(head, &mut at)?)),
        });
    }
    if start[..7] != *RAR4 {
        return None;
    }
    file.seek(SeekFrom::Start(7)).ok()?;
    let mut first = false;
    for _ in 0..MOST_HEADERS {
        let at = file.stream_position().ok()?;
        let mut head = [0u8; 7];
        if file.read_exact(&mut head).is_err() {
            break;
        }
        let flags = u16::from_le_bytes([head[3], head[4]]);
        let size = u64::from(u16::from_le_bytes([head[5], head[6]]));
        let mut rest = vec![0u8; size.checked_sub(7)? as usize];
        if file.read_exact(&mut rest).is_err() {
            break;
        }
        let long = |at: usize| rest.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let mut data = 0u64;
        match head[2] {
            0x73 if flags & 1 == 0 => return Some(Volume::Alone),
            0x73 => first = flags & 0x0100 != 0,
            0x74 => {
                data = u64::from(long(0)?);
                if flags & 0x0100 != 0 {
                    data |= u64::from(long(25)?) << 32;
                }
            }
            // The end of a volume can say which one it is, after its checksum.
            0x7b => {
                let place = if flags & 2 != 0 { 4 } else { 0 };
                let number = rest.get(place..place + 2).filter(|_| flags & 8 != 0);
                let number = number.map(|n| u64::from(u16::from_le_bytes([n[0], n[1]])));
                return Some(Volume::Number(number.or(first.then_some(0))));
            }
            _ if flags & 0x8000 != 0 => data = u64::from(long(0)?),
            _ => {}
        }
        file.seek(SeekFrom::Start(at.checked_add(size)?.checked_add(data)?)).ok()?;
    }
    Some(Volume::Number(first.then_some(0)))
}

/// Read the headers of a RAR file. `None` when it is not a RAR file or cannot be read.
pub fn peek(path: &Path) -> Option<Peek> {
    let mut file = File::open(path).ok()?;
    let mut start = [0u8; 8];
    file.read_exact(&mut start).ok()?;
    if start == *RAR5 {
        Some(peek_rar5(&mut file))
    } else if start[..7] == *RAR4 {
        file.seek(SeekFrom::Start(7)).ok()?;
        Some(peek_rar4(&mut file))
    } else {
        None
    }
}

fn peek_rar4(file: &mut File) -> Peek {
    let mut peek = Peek::default();
    for _ in 0..MOST_HEADERS {
        let Ok(at) = file.stream_position() else { break };
        let mut head = [0u8; 7];
        if file.read_exact(&mut head).is_err() {
            break;
        }
        let kind = head[2];
        let flags = u16::from_le_bytes([head[3], head[4]]);
        let size = u16::from_le_bytes([head[5], head[6]]) as u64;
        if size < 7 {
            break;
        }
        let mut rest = vec![0u8; (size - 7) as usize];
        if file.read_exact(&mut rest).is_err() {
            break;
        }
        let mut data = 0u64;
        match kind {
            // The archive header. With this flag every header after it is encrypted.
            0x73 if flags & 0x0080 != 0 => {
                peek.encrypted = true;
                break;
            }
            0x74 if rest.len() >= 25 => {
                data = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as u64;
                let name_size = u16::from_le_bytes([rest[19], rest[20]]) as usize;
                let mut name_at = 25usize;
                if flags & 0x0100 != 0 && rest.len() >= 33 {
                    data |= (u32::from_le_bytes([rest[25], rest[26], rest[27], rest[28]]) as u64) << 32;
                    name_at = 33;
                }
                if flags & 0x0004 != 0 {
                    peek.encrypted = true;
                }
                if let Some(end_name) = name_at.checked_add(name_size)
                    && let Some(raw) = rest.get(name_at..end_name)
                {
                    // A name in two forms has the plain one first, up to a zero byte.
                    let plain = raw.split(|b| *b == 0).next().unwrap_or(raw);
                    peek.names.push(String::from_utf8_lossy(plain).replace('\\', "/"));
                }
            }
            // The end of the archive.
            0x7b => break,
            _ if flags & 0x8000 != 0 && rest.len() >= 4 => {
                data = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as u64;
            }
            _ => {}
        }
        let Some(next_pos) = at.checked_add(size).and_then(|pos| pos.checked_add(data)) else {
            break;
        };
        if next_pos <= at || file.seek(SeekFrom::Start(next_pos)).is_err() {
            break;
        }
    }
    peek
}

/// A number of the RAR5 format: seven bits a byte, the lowest first, the top bit says "more".
fn vint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..70).step_by(7) {
        let byte = *bytes.get(*at)?;
        *at += 1;
        if shift == 63 && (byte & 0x7e) != 0 {
            return None;
        }
        value |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn peek_rar5(file: &mut File) -> Peek {
    let mut peek = Peek::default();
    for _ in 0..MOST_HEADERS {
        // The checksum, then the size of the header as a number of up to three bytes.
        let mut start = [0u8; 7];
        let Ok(at) = file.stream_position() else { break };
        let Ok(got) = file.read(&mut start) else { break };
        if got < 6 {
            break;
        }
        let mut cursor = 4;
        let Some(size) = vint(&start[..got], &mut cursor) else { break };
        if size == 0 || size > 2 * 1024 * 1024 {
            break;
        }
        let Some(body_at) = at.checked_add(cursor as u64) else { break };
        let mut body = vec![0u8; size as usize];
        if file.seek(SeekFrom::Start(body_at)).is_err() || file.read_exact(&mut body).is_err() {
            break;
        }
        let mut p = 0;
        let (Some(kind), Some(flags)) = (vint(&body, &mut p), vint(&body, &mut p)) else { break };
        let extra = if flags & 1 != 0 { vint(&body, &mut p).unwrap_or(0) } else { 0 };
        let data = if flags & 2 != 0 { vint(&body, &mut p).unwrap_or(0) } else { 0 };
        match kind {
            // Every header after this one is encrypted.
            4 => {
                peek.encrypted = true;
                break;
            }
            2 => {
                let file_flags = vint(&body, &mut p).unwrap_or(0);
                let _unpacked = vint(&body, &mut p);
                let _attributes = vint(&body, &mut p);
                if file_flags & 2 != 0 {
                    p = p.saturating_add(4);
                }
                if file_flags & 4 != 0 {
                    p = p.saturating_add(4);
                }
                let _compression = vint(&body, &mut p);
                let _host = vint(&body, &mut p);
                if let Some(length) = vint(&body, &mut p)
                    && let Ok(len) = usize::try_from(length)
                    && let Some(end_name) = p.checked_add(len)
                    && let Some(raw) = body.get(p..end_name)
                {
                    peek.names.push(String::from_utf8_lossy(raw).replace('\\', "/"));
                }
                // The extra area is the end of the header: records of a size, a type and data.
                if extra > 0 {
                    let extra_len = usize::try_from(extra).unwrap_or(body.len()).min(body.len());
                    let mut e = body.len() - extra_len;
                    while e < body.len() {
                        let Some(record) = vint(&body, &mut e) else { break };
                        let Ok(rec_len) = usize::try_from(record) else { break };
                        let Some(next) = e.checked_add(rec_len) else { break };
                        if next <= e || next > body.len() {
                            break;
                        }
                        if vint(&body, &mut e) == Some(1) {
                            peek.encrypted = true;
                        }
                        e = next;
                    }
                }
            }
            5 => break,
            _ => {}
        }
        let Some(next_pos) = body_at.checked_add(size).and_then(|pos| pos.checked_add(data)) else {
            break;
        };
        if next_pos <= at || file.seek(SeekFrom::Start(next_pos)).is_err() {
            break;
        }
    }
    peek
}

/// Programs and scripts: what a fake release holds in place of a video.
const UNWANTED: &[&str] = &["exe", "scr", "lnk", "bat", "cmd", "com", "pif", "vbs", "msi", "ps1", "jar"];

/// Why an archive cannot be opened.
pub const NEEDS_PASSWORD: &str = "the archive needs a password and the release does not give one";

/// Why a download whose first archive part looks like this is not worth finishing, if so.
pub fn problem(peek: &Peek, has_password: bool) -> Option<String> {
    if peek.encrypted && !has_password {
        return Some(NEEDS_PASSWORD.into());
    }
    let ending = |name: &str| name.rsplit('.').next().unwrap_or_default().to_lowercase();
    let unwanted = peek.names.iter().find(|name| UNWANTED.contains(&ending(name).as_str()))?;
    // A program beside a video can be a harmless extra; a program alone is a fake.
    let only_unwanted = peek.names.iter().all(|name| UNWANTED.contains(&ending(name).as_str()));
    only_unwanted.then(|| format!("the archive holds a program ({unwanted}) and no video: it is a fake"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("alphareign-rarpeek-{}-{name}", std::process::id()));
        File::create(&path).unwrap().write_all(bytes).unwrap();
        path
    }

    /// A RAR4 file header for `name`, with `flags` and `packed` bytes of data after it.
    fn rar4_file(name: &str, flags: u16, packed: u32) -> Vec<u8> {
        let size = 7 + 25 + name.len();
        let mut h = vec![0, 0, 0x74];
        h.extend(flags.to_le_bytes());
        h.extend((size as u16).to_le_bytes());
        h.extend(packed.to_le_bytes());
        h.extend([0u8; 15]);
        h.extend((name.len() as u16).to_le_bytes());
        h.extend([0u8; 4]);
        h.extend(name.as_bytes());
        h.extend(vec![0xAA; packed as usize]);
        h
    }

    #[test]
    fn an_old_archive_gives_its_names_and_says_when_a_file_needs_a_password() {
        let mut bytes = RAR4.to_vec();
        bytes.extend([0, 0, 0x73, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend(rar4_file("Heat.1995.mkv", 0x8000, 40));
        bytes.extend(rar4_file("setup.exe", 0x8004, 10));
        let path = write("old.rar", &bytes);
        let peek = peek(&path).unwrap();
        assert_eq!(peek.names, ["Heat.1995.mkv", "setup.exe"]);
        assert!(peek.encrypted);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_old_archive_with_hidden_names_is_seen_as_needing_a_password() {
        let mut bytes = RAR4.to_vec();
        bytes.extend([0, 0, 0x73, 0x80, 0, 13, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend([0x5a; 64]);
        let path = write("hidden.rar", &bytes);
        assert_eq!(peek(&path).unwrap(), Peek { encrypted: true, names: vec![] });
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_new_archive_gives_its_names_and_its_encryption() {
        // Main header: type 1, no flags, archive flags 0.
        let mut bytes = RAR5.to_vec();
        bytes.extend([0, 0, 0, 0, 3, 1, 0, 0]);
        // File header: type 2, flags 3 (extra area and data), extra 3, data 5, then the file
        // fields, the name, and one extra record of type 1 (encryption).
        let name = b"Show.S01E01.mkv";
        let mut body = vec![2, 3, 3, 5, 0, 100, 0, 0, 0, name.len() as u8];
        body.extend(name);
        body.extend([2, 1, 0]);
        bytes.extend([0, 0, 0, 0, body.len() as u8]);
        bytes.extend(&body);
        bytes.extend([0xBB; 5]);
        // A second file with nothing extra.
        let mut body = vec![2, 0, 0, 0, 0, 0, 0, 3];
        body.extend(b"a.b");
        bytes.extend([0, 0, 0, 0, body.len() as u8]);
        bytes.extend(&body);
        let path = write("new.rar", &bytes);
        let peek = peek(&path).unwrap();
        assert_eq!(peek.names, ["Show.S01E01.mkv", "a.b"]);
        assert!(peek.encrypted);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_password_or_a_lone_program_is_a_problem_and_a_video_is_not() {
        let peek = |encrypted, names: &[&str]| Peek { encrypted, names: names.iter().map(|n| n.to_string()).collect() };
        assert!(problem(&peek(true, &["Heat.mkv"]), false).unwrap().contains("password"));
        assert_eq!(problem(&peek(true, &["Heat.mkv"]), true), None);
        assert!(problem(&peek(false, &["Heat.1995.1080p.exe"]), false).unwrap().contains("fake"));
        assert_eq!(problem(&peek(false, &["Heat.mkv", "codec.exe"]), false), None);
        assert_eq!(problem(&peek(false, &["Heat.mkv"]), false), None);
        assert_eq!(problem(&peek(false, &[]), false), None);
    }

    #[test]
    fn crafted_rar5_wrapping_extra_record_does_not_loop_or_panic() {
        fn push_vint(out: &mut Vec<u8>, mut n: u64) {
            loop {
                let mut byte = (n & 0x7f) as u8;
                n >>= 7;
                if n != 0 {
                    byte |= 0x80;
                }
                out.push(byte);
                if n == 0 {
                    break;
                }
            }
        }
        let mut bytes = RAR5.to_vec();
        let name = b"bad.mkv";
        // Craft an extra area whose record size wraps 64-bit arithmetic (u64::MAX - 9).
        let mut extra_area = Vec::new();
        push_vint(&mut extra_area, u64::MAX - 9);
        extra_area.push(1);
        let mut body = vec![2, 1, extra_area.len() as u8, 0, 0, 0, 0, 0, name.len() as u8];
        body.extend_from_slice(name);
        body.extend_from_slice(&extra_area);
        bytes.extend_from_slice(&[0, 0, 0, 0, body.len() as u8]);
        bytes.extend_from_slice(&body);

        let path = write("wrap-rar5.rar", &bytes);
        let got = peek(&path).unwrap();
        assert_eq!(got.names, ["bad.mkv"]);
        std::fs::remove_file(path).unwrap();
    }
}
