//! Plain lines from styled subtitles (ASS), for the text track of an MP4: every player shows those,
//! and none draws the styles. The styled file itself is kept beside the film for our own player.
//!
//! Kept: what is spoken and sung, with its italics. A sign on the screen comes in [brackets], and only
//! while nobody speaks. Left out: drawings and karaoke.

/// Styles that hold the second and third writing of a song's text, syllable by syllable.
const KARAOKE_STYLES: [&str; 3] = ["romaji", "kanji", "kara"];
const SIGN_STYLES: [&str; 5] = ["sign", "title", "caption", "typeset", "eyecatch"];
/// A sign that moves is written anew for every picture: pieces closer than this are one.
const SAME: f64 = 0.15;

#[derive(Debug, Clone, PartialEq)]
struct Line {
    start: f64,
    end: f64,
    text: String,
    sign: bool,
}

/// The plain lines as SubRip; empty when nothing is left.
pub fn from_ass(ass: &str) -> String {
    let mut out = String::new();
    for (n, (start, end, text)) in one_at_a_time(lines(ass)).into_iter().enumerate() {
        out.push_str(&format!("{}\n{} --> {}\n{text}\n\n", n + 1, clock(start), clock(end)));
    }
    out
}

fn lines(ass: &str) -> Vec<Line> {
    let mut section = String::new();
    let mut columns: Vec<String> = Vec::new();
    let mut italic_styles: Vec<String> = Vec::new();
    let mut out: Vec<Line> = Vec::new();
    let names = |list: &str| list.split(',').map(|c| c.trim().to_ascii_lowercase()).collect::<Vec<_>>();
    for line in ass.lines() {
        let line = line.trim_start_matches('\u{feff}').trim_end_matches('\r');
        if line.starts_with('[') {
            section = line.to_ascii_lowercase();
            columns.clear();
            continue;
        }
        let Some((kind, rest)) = line.split_once(':') else { continue };
        let rest = rest.trim_start();
        match (kind, section.contains("styles"), section.contains("events")) {
            ("Format", ..) => columns = names(rest),
            ("Style", true, _) => {
                let values: Vec<&str> = rest.split(',').map(str::trim).collect();
                let value = |name: &str| columns.iter().position(|c| c == name).and_then(|i| values.get(i).copied());
                if let (Some(name), Some(italic)) = (value("name"), value("italic"))
                    && italic != "0"
                {
                    italic_styles.push(name.trim_start_matches('*').to_string());
                }
            }
            ("Dialogue", _, true) => {
                // The text is the last column and may hold commas.
                let values: Vec<&str> = rest.splitn(columns.len().max(1), ',').collect();
                let value = |name: &str| columns.iter().position(|c| c == name).and_then(|i| values.get(i).copied());
                let (Some(start), Some(end), Some(text)) =
                    (value("start").and_then(seconds), value("end").and_then(seconds), value("text"))
                else {
                    continue;
                };
                let style = value("style").unwrap_or("").trim().trim_start_matches('*');
                let italic = italic_styles.iter().any(|s| s == style);
                let style = style.to_ascii_lowercase();
                if end <= start || KARAOKE_STYLES.iter().any(|k| style.contains(k)) {
                    continue;
                }
                let Some((text, placed)) = plain(text, italic) else { continue };
                let sign = placed || SIGN_STYLES.iter().any(|s| style.contains(s));
                out.push(Line { start, end, text, sign });
            }
            _ => {}
        }
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    // The pieces of a moving sign, and a line drawn twice (its outline, say), are one line.
    let mut joined: Vec<Line> = Vec::new();
    for line in out {
        let same = joined
            .iter_mut()
            .rev()
            .take(40)
            .find(|l| l.text == line.text && l.sign == line.sign && line.start <= l.end + SAME);
        match same {
            Some(before) => before.end = before.end.max(line.end),
            None => joined.push(line),
        }
    }
    joined
}

/// A line's words, with `<i>` for italics, and whether it has a place of its own on the screen. None
/// for karaoke, drawings and lines without words.
fn plain(text: &str, italic: bool) -> Option<(String, bool)> {
    let (mut out, mut placed, mut on) = (String::new(), false, false);
    let mut wanted = italic;
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('{')
            && let Some((tags, after)) = after.split_once('}')
        {
            for tag in tags.split('\\').skip(1) {
                let tag = tag.trim();
                let number = |name: &str| tag.strip_prefix(name).and_then(|v| v.parse::<i64>().ok());
                if ["pos(", "move(", "clip(", "iclip(", "org("].iter().any(|t| tag.starts_with(t)) {
                    placed = true;
                } else if number("p").is_some_and(|scale| scale > 0)
                    || ["k", "kf", "ko", "K", "kt"].iter().any(|k| number(k).is_some())
                {
                    return None;
                } else if let Some(i) = number("i") {
                    wanted = i != 0;
                } else if tag == "i" || tag.starts_with('r') {
                    wanted = italic;
                }
            }
            rest = after;
            continue;
        }
        // To the next brace; one that stands here never closes, and is a letter like others.
        let end = rest.char_indices().skip(1).find(|(_, c)| *c == '{').map_or(rest.len(), |(i, _)| i);
        let words = rest[..end].replace("\\N", "\n").replace("\\n", " ").replace("\\h", " ");
        if on != wanted && !words.trim().is_empty() {
            out.push_str(if wanted { "<i>" } else { "</i>" });
            on = wanted;
        }
        out.push_str(&words);
        rest = &rest[end..];
    }
    if on {
        out.push_str("</i>");
    }
    let clean = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
    clean.replace("<i>", "").replace("</i>", "").chars().any(char::is_alphanumeric).then_some((clean, placed))
}

/// MP4 shows one text at a time: what is said together stands together, and a sign waits for silence.
fn one_at_a_time(lines: Vec<Line>) -> Vec<(f64, f64, String)> {
    let mut edges: Vec<f64> = lines.iter().flat_map(|l| [l.start, l.end]).collect();
    edges.sort_by(f64::total_cmp);
    edges.dedup_by(|a, b| (*a - *b).abs() < 0.001);
    let mut out: Vec<(f64, f64, String)> = Vec::new();
    let mut first = 0;
    for pair in edges.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        // Lines are in the order they begin; those long gone are not looked at again.
        while first < lines.len() && lines[first].end <= from {
            first += 1;
        }
        let shown: Vec<&Line> =
            lines[first..].iter().take_while(|l| l.start < to - 0.0005).filter(|l| l.end > from + 0.0005).collect();
        let spoken: Vec<&&Line> = shown.iter().filter(|l| !l.sign).collect();
        let mut texts: Vec<String> = if spoken.is_empty() {
            shown
                .iter()
                .map(|l| format!("[{}]", l.text.replace("<i>", "").replace("</i>", "").replace('\n', " ")))
                .collect()
        } else {
            spoken.iter().map(|l| l.text.clone()).collect()
        };
        let mut seen = std::collections::HashSet::new();
        texts.retain(|t| seen.insert(t.clone()));
        // A wall of signs helps nobody.
        texts.truncate(3);
        if texts.is_empty() {
            continue;
        }
        let text = texts.join("\n");
        match out.last_mut() {
            Some(last) if last.2 == text && from - last.1 < 0.002 => last.1 = to,
            _ => out.push((from, to, text)),
        }
    }
    // What stands for a blink between two others is not readable.
    out.retain(|(from, to, _)| to - from >= 0.05);
    out
}

/// "0:01:02.34" of ASS.
fn seconds(text: &str) -> Option<f64> {
    let mut parts = text.trim().split(':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    Some(h.parse::<f64>().ok()? * 3600.0 + m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?)
}

fn clock(at: f64) -> String {
    let ms = (at * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ass(events: &str) -> String {
        format!(
            "\u{feff}[Script Info]\r\nTitle: x\r\n\r\n[V4+ Styles]\r\n\
             Format: Name, Fontname, Fontsize, PrimaryColour, Bold, Italic\r\n\
             Style: Default,Arial,20,&H00FFFFFF,0,0\r\nStyle: Thoughts,Arial,20,&H00FFFFFF,0,-1\r\n\r\n[Events]\r\n\
             Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\r\n{events}"
        )
    }

    fn line(from: &str, to: &str, style: &str, text: &str) -> String {
        format!("Dialogue: 0,0:00:{from},0:00:{to},{style},,0,0,0,,{text}\r\n")
    }

    fn texts(events: &str) -> Vec<String> {
        from_ass(&ass(events))
            .split("\n\n")
            .filter(|b| !b.is_empty())
            .map(|b| b.splitn(3, '\n').nth(2).unwrap().into())
            .collect()
    }

    #[test]
    fn words_stay_with_their_italics_and_styles_go() {
        let events = line("01.00", "02.50", "Default", "{\\an8\\fs30\\c&HFF&}Hello, {\\i1}you{\\i0} there,\\Nfriend")
            + &line("03.00", "04.00", "Thoughts", "Who is that?")
            + &line("05.00", "06.00", "Default", "¿Qué? {no tag} 日本");
        assert_eq!(
            from_ass(&ass(&events)),
            "1\n00:00:01,000 --> 00:00:02,500\nHello, <i>you</i> there,\nfriend\n\n\
             2\n00:00:03,000 --> 00:00:04,000\n<i>Who is that?</i>\n\n\
             3\n00:00:05,000 --> 00:00:06,000\n¿Qué?  日本\n\n"
        );
    }

    #[test]
    fn a_sign_stands_in_brackets_only_while_nobody_speaks() {
        let events = line("01.00", "05.00", "Default", "{\\pos(100,200)}School\\Nfestival")
            + &line("02.00", "03.00", "Default", "Look at that!");
        assert_eq!(texts(&events), ["[School festival]", "Look at that!", "[School festival]"]);
    }

    #[test]
    fn karaoke_drawings_and_comments_are_left_out() {
        let events = line("01.00", "02.00", "OP", "{\\k20}ka{\\k30}ze")
            + &line("01.00", "02.00", "OP Romaji", "kaze ga")
            + &line("02.00", "03.00", "Default", "{\\p1}m 0 0 l 100 0 100 100{\\p0}")
            + "Comment: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,a note\r\n"
            + &line("03.00", "04.00", "Default", "{\\blur2}...");
        assert_eq!(from_ass(&ass(&events)), "");
        assert_eq!(from_ass(""), "");
        assert_eq!(from_ass("[Events]\nDialogue: broken {"), "");
    }

    #[test]
    fn a_sign_drawn_for_every_picture_is_one_and_people_speaking_together_stand_together() {
        let moving: String = (0..20)
            .map(|n| {
                line(
                    &format!("01.{:02}", n * 4),
                    &format!("01.{:02}", n * 4 + 4),
                    "Sign",
                    &format!("{{\\pos({n},5)}}Cafe"),
                )
            })
            .collect();
        assert_eq!(from_ass(&ass(&moving)), "1\n00:00:01,000 --> 00:00:01,800\n[Cafe]\n\n");
        let both = line("01.00", "03.00", "Default", "One") + &line("02.00", "04.00", "Default", "Two");
        assert_eq!(texts(&both), ["One", "One\nTwo", "Two"]);
    }
}
