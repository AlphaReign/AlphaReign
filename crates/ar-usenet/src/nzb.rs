//! Reads an NZB file: the list of files in a post and the articles each is split into.

use ar_parser::xml::{attribute, child_text, opening_tags, unescape};

use crate::UsenetError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub number: u32,
    /// Size of the encoded article, as the poster reported it.
    pub bytes: u64,
    /// The article's message id, without angle brackets.
    pub message_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NzbFile {
    pub subject: String,
    /// File name taken from the subject. The yEnc header may correct it later.
    pub name: String,
    /// True when `name` came from the subject rather than a generated `file-N` placeholder.
    pub named_by_subject: bool,
    pub groups: Vec<String>,
    /// In article order.
    pub segments: Vec<Segment>,
}

impl NzbFile {
    pub fn bytes(&self) -> u64 {
        self.segments.iter().map(|s| s.bytes).sum()
    }

    pub fn is_par2(&self) -> bool {
        self.name.to_lowercase().ends_with(".par2")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Nzb {
    pub files: Vec<NzbFile>,
    /// Password for the archives, when the poster put one in the NZB.
    pub password: Option<String>,
}

impl Nzb {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(NzbFile::bytes).sum()
    }
}

pub fn parse(xml: &str) -> Result<Nzb, UsenetError> {
    if !xml.contains("<nzb") {
        return Err(UsenetError::BadNzb("it is not an NZB document".into()));
    }
    let mut nzb = Nzb::default();
    for (tag, start) in opening_tags(xml, "meta") {
        if attribute(tag, "type").as_deref() == Some("password")
            && let Some(end) = xml[start..].find("</meta>")
        {
            let password = unescape(xml[start..start + end].trim());
            nzb.password = Some(password).filter(|p| !p.is_empty());
        }
    }
    for (tag, start) in opening_tags(xml, "file") {
        let Some(length) = xml[start..].find("</file>") else { break };
        let body = &xml[start..start + length];
        let subject = attribute(tag, "subject").unwrap_or_default();

        let mut groups = Vec::new();
        for (_, group_start) in opening_tags(body, "group") {
            if let Some(end) = body[group_start..].find("</group>") {
                groups.push(unescape(body[group_start..group_start + end].trim()));
            }
        }
        let mut segments = Vec::new();
        for (segment_tag, segment_start) in opening_tags(body, "segment") {
            let Some(end) = body[segment_start..].find("</segment>") else { continue };
            let message_id = unescape(body[segment_start..segment_start + end].trim());
            let number = attribute(segment_tag, "number").and_then(|n| n.parse().ok());
            if let (Some(number), false) = (number, message_id.is_empty()) {
                segments.push(Segment {
                    number,
                    bytes: attribute(segment_tag, "bytes").and_then(|b| b.parse().ok()).unwrap_or(0),
                    message_id: message_id.trim_matches(|c| c == '<' || c == '>').to_string(),
                });
            }
        }
        if segments.is_empty() {
            continue;
        }
        segments.sort_by_key(|s| s.number);
        segments.dedup_by_key(|s| s.number);
        let parsed_name = name_from_subject(&subject);
        let named_by_subject = parsed_name.is_some();
        let name = parsed_name.unwrap_or_else(|| format!("file-{}", nzb.files.len() + 1));
        nzb.files.push(NzbFile { subject, name, named_by_subject, groups, segments });
    }
    merge_repeated_files(&mut nzb.files);
    if nzb.files.is_empty() {
        return Err(UsenetError::BadNzb("it lists no files".into()));
    }
    let _ = child_text; // kept for callers that read other NZB fields
    Ok(nzb)
}

/// One file listed twice, as an NZB of a post with a repost in it often has, becomes one entry
/// with the articles of both. Kept twice, the second copy would be saved as `2-name`, and an
/// archive with such a part reports a missing volume when it is unpacked.
fn merge_repeated_files(files: &mut Vec<NzbFile>) {
    let mut kept: Vec<NzbFile> = Vec::with_capacity(files.len());
    for file in files.drain(..) {
        // A file whose subject named nothing has a made-up name, which says nothing about others.
        let named = file.named_by_subject;
        match kept.iter_mut().find(|k| named && k.name.eq_ignore_ascii_case(&file.name)) {
            Some(first) => {
                for segment in file.segments {
                    if !first.segments.iter().any(|s| s.number == segment.number) {
                        first.segments.push(segment);
                    }
                }
                first.segments.sort_by_key(|s| s.number);
            }
            None => kept.push(file),
        }
    }
    *files = kept;
}

/// The file name in a subject such as `[1/8] - "movie.part01.rar" yEnc (1/200)`.
pub fn name_from_subject(subject: &str) -> Option<String> {
    let start = subject.find('"')? + 1;
    let end = start + subject[start..].find('"')?;
    safe_file_name(&subject[start..end])
}

/// A name with no folder parts, safe to create inside the download folder.
pub fn safe_file_name(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next()?.trim();
    let cleaned: String =
        last.chars().filter(|c| !c.is_control() && !matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')).collect();
    let cleaned = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    (!cleaned.is_empty() && cleaned != "..").then_some(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE nzb PUBLIC "-//newzBin//DTD NZB 1.1//EN" "http://www.newzbin.com/DTD/nzb/nzb-1.1.dtd">
<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
 <head><meta type="title">Heat 1995</meta><meta type="password">s3cr&amp;t</meta></head>
 <file poster="a@b.c" date="1700000000" subject="[1/2] - &quot;heat.part1.rar&quot; yEnc (1/2)">
  <groups><group>alt.binaries.movies</group><group>alt.binaries.misc</group></groups>
  <segments>
   <segment bytes="700" number="2">part2@example</segment>
   <segment bytes="739" number="1">&lt;part1@example&gt;</segment>
  </segments>
 </file>
 <file subject="heat.vol00+01.par2 yEnc (1/1)">
  <groups><group>alt.binaries.movies</group></groups>
  <segments><segment bytes="100" number="1">par@example</segment></segments>
 </file>
 <file subject="empty"><groups/><segments/></file>
</nzb>"#;

    #[test]
    fn reads_files_segments_groups_and_password() {
        let nzb = parse(SAMPLE).unwrap();
        assert_eq!(nzb.password.as_deref(), Some("s3cr&t"));
        assert_eq!(nzb.files.len(), 2);
        let first = &nzb.files[0];
        assert_eq!(first.name, "heat.part1.rar");
        assert_eq!(first.groups, ["alt.binaries.movies", "alt.binaries.misc"]);
        assert_eq!(
            first.segments.iter().map(|s| (s.number, s.message_id.as_str())).collect::<Vec<_>>(),
            [(1, "part1@example"), (2, "part2@example")]
        );
        assert_eq!(first.bytes(), 1439);
        assert_eq!(nzb.files[1].name, "file-2", "a subject without quotes has no name yet");
        assert_eq!(nzb.bytes(), 1539);
        assert!(parse("<html/>").is_err());
        assert!(parse("<nzb></nzb>").is_err());
    }

    #[test]
    fn file_names_cannot_leave_the_download_folder() {
        assert_eq!(safe_file_name("../../etc/passwd").as_deref(), Some("passwd"));
        assert_eq!(safe_file_name("C:\\Users\\x\\movie.mkv").as_deref(), Some("movie.mkv"));
        assert_eq!(safe_file_name("a:b*c?.mkv").as_deref(), Some("abc.mkv"));
        assert_eq!(safe_file_name(".."), None);
        assert_eq!(safe_file_name("  "), None);
    }
}

#[cfg(test)]
mod repeated_tests {
    use super::parse;

    #[test]
    fn a_file_listed_twice_is_one_file_with_the_articles_of_both() {
        let xml = r#"<nzb>
 <file subject="[1/2] - &quot;m.part01.rar&quot; yEnc (1/2)"><groups><group>a.b</group></groups>
  <segments><segment bytes="10" number="1">one@x</segment></segments></file>
 <file subject="[2/2] - &quot;m.part02.rar&quot; yEnc (1/1)"><groups><group>a.b</group></groups>
  <segments><segment bytes="10" number="1">two@x</segment></segments></file>
 <file subject="repost - &quot;M.PART01.RAR&quot; yEnc (2/2)"><groups><group>a.b</group></groups>
  <segments><segment bytes="10" number="1">again@x</segment><segment bytes="10" number="2">rest@x</segment></segments></file>
 <file subject="no name"><groups/><segments><segment bytes="1" number="1">a@x</segment></segments></file>
 <file subject="no name either"><groups/><segments><segment bytes="1" number="1">b@x</segment></segments></file>
</nzb>"#;
        let nzb = parse(xml).unwrap();
        let names: Vec<&str> = nzb.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["m.part01.rar", "m.part02.rar", "file-4", "file-5"]);
        // The first copy's article 1 is kept, and article 2 comes from the repost.
        let ids: Vec<&str> = nzb.files[0].segments.iter().map(|s| s.message_id.as_str()).collect();
        assert_eq!(ids, ["one@x", "rest@x"]);
    }
}
