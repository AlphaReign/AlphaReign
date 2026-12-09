//! The ED2K hash, by which AniDB knows a file: the MD4 of the file when it is one part of
//! 9 728 000 bytes or less, else the MD4 of the MD4s of its parts.

use std::path::Path;

use md4::{Digest, Md4};
use tokio::io::AsyncReadExt;

pub const PART_BYTES: usize = 9_728_000;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hash what `reader` gives. Used on files; a slice of bytes can be read too.
pub async fn hash_reader(mut reader: impl tokio::io::AsyncRead + Unpin) -> std::io::Result<String> {
    let mut part_hashes: Vec<u8> = Vec::new();
    let mut parts = 0usize;
    let mut first: Option<[u8; 16]> = None;
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut hasher = Md4::new();
    let mut in_part = 0usize;
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        let mut data = &buffer[..read];
        while !data.is_empty() {
            let take = data.len().min(PART_BYTES - in_part);
            hasher.update(&data[..take]);
            in_part += take;
            data = &data[take..];
            if in_part == PART_BYTES {
                let digest: [u8; 16] = hasher.finalize_reset().into();
                first.get_or_insert(digest);
                part_hashes.extend_from_slice(&digest);
                parts += 1;
                in_part = 0;
            }
        }
    }
    // What is left after the last whole part. A file that ends on a part's edge has nothing left.
    if in_part > 0 || parts == 0 {
        let digest: [u8; 16] = hasher.finalize().into();
        first.get_or_insert(digest);
        part_hashes.extend_from_slice(&digest);
        parts += 1;
    }
    Ok(match (parts, first) {
        (1, Some(only)) => hex(&only),
        _ => hex(&Md4::digest(&part_hashes)),
    })
}

/// The ED2K hash of a file, in lower-case hex.
pub async fn hash_file(path: &Path) -> std::io::Result<String> {
    hash_reader(tokio::fs::File::open(path).await?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn of_zeros(count: usize) -> String {
        hash_reader(&vec![0u8; count][..]).await.unwrap()
    }

    #[tokio::test]
    async fn the_known_hashes_of_runs_of_zero_bytes() {
        assert_eq!(hash_reader(&b""[..]).await.unwrap(), "31d6cfe0d16ae931b73c59d7e0c089c0");
        // One part exactly: the hash of the part itself.
        assert_eq!(of_zeros(PART_BYTES).await, "d7def262a127cd79096a108e7a9fc138");
        // Two parts exactly: the hash of the two part hashes.
        assert_eq!(of_zeros(2 * PART_BYTES).await, "194ee9e4fa79b2ee9f8829284c466051");
        // One byte more than a part makes a second, short part.
        assert_eq!(of_zeros(PART_BYTES + 1).await, "06329e9dba1373512c06386fe29e3c65");
    }
}
