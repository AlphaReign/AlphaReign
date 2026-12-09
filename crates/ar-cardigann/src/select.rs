//! Finding elements in a page with the selectors definitions use. They are CSS selectors plus
//! `:contains("text")`, which comes from jQuery and which no CSS engine knows.

use scraper::{ElementRef, Selector};

/// The first `:contains(...)` in a selector: (what stands before it, the text, what stands after it).
fn split_contains(selector: &str) -> Option<(String, String, String)> {
    let at = selector.find(":contains(")?;
    let after = &selector[at + ":contains(".len()..];
    // The text may be quoted and may hold brackets; find the bracket that closes it.
    let (text, rest) = if let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let body = &after[1..];
        let end = body.find(quote)?;
        let rest = body[end + 1..].strip_prefix(')')?;
        (body[..end].to_string(), rest.to_string())
    } else {
        let end = after.find(')')?;
        (after[..end].to_string(), after[end + 1..].to_string())
    };
    Some((selector[..at].to_string(), text, rest))
}

/// Split a selector list at the commas that are not inside brackets or quotes.
fn alternatives(selector: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let (mut depth, mut quote, mut current) = (0i32, None::<char>, String::new());
    for c in selector.chars() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => depth -= 1,
            (None, ',') if depth == 0 => {
                parts.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    parts.push(current);
    parts.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

fn text_of(element: &ElementRef) -> String {
    element.text().collect::<String>()
}

/// Every element under `root` that the selector names, in page order within each alternative.
pub fn select_all<'a>(root: ElementRef<'a>, selector: &str) -> Vec<ElementRef<'a>> {
    let mut found: Vec<ElementRef<'a>> = Vec::new();
    for alternative in alternatives(selector) {
        for element in select_one_alternative(root, &alternative) {
            if !found.iter().any(|known| known.id() == element.id()) {
                found.push(element);
            }
        }
    }
    found
}

fn select_one_alternative<'a>(root: ElementRef<'a>, selector: &str) -> Vec<ElementRef<'a>> {
    match split_contains(selector) {
        None => match Selector::parse(selector) {
            Ok(parsed) => root.select(&parsed).collect(),
            Err(_) => Vec::new(),
        },
        Some((before, text, after)) => {
            // "a:contains(x)" has "a" before; ":contains(x)" alone means any element.
            let before = if before.trim().is_empty() || before.ends_with([' ', '>', '+', '~']) {
                format!("{before}*")
            } else {
                before
            };
            let holders: Vec<ElementRef<'a>> = match Selector::parse(&before) {
                Ok(parsed) => root.select(&parsed).filter(|e| text_of(e).contains(&text)).collect(),
                Err(_) => Vec::new(),
            };
            let rest = after.trim_start();
            if rest.is_empty() {
                return holders;
            }
            if !after.starts_with([' ', '>', '+', '~']) {
                // More conditions on the same element, such as `a:contains(x):not(.y)`: checked on each holder.
                let own = format!("*{rest}");
                return match Selector::parse(&own) {
                    Ok(parsed) => holders.into_iter().filter(|e| parsed.matches(e)).collect(),
                    Err(_) => holders.into_iter().flat_map(|e| select_one_alternative(e, rest)).collect(),
                };
            }
            // What follows is looked for inside each holder. A child or sibling sign is read as "inside".
            let inside = rest.trim_start_matches(['>', '+', '~']).trim_start();
            holders.into_iter().flat_map(|holder| select_one_alternative(holder, inside)).collect()
        }
    }
}

/// The text of an element without the parts that the `remove` selector names.
pub fn text_without(element: ElementRef, remove: Option<&str>) -> String {
    let Some(remove) = remove.filter(|r| !r.trim().is_empty()) else { return text_of(&element) };
    let removed: Vec<_> = select_all(element, remove).iter().map(|e| e.id()).collect();
    if removed.is_empty() {
        return text_of(&element);
    }
    let mut out = String::new();
    for node in element.descendants() {
        if let Some(text) = node.value().as_text() {
            let hidden = node.ancestors().any(|ancestor| removed.contains(&ancestor.id()));
            if !hidden {
                out.push_str(text);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    const PAGE: &str = r#"<table>
      <tr class="row"><td>Movies</td><td><a href="/a">First <b>NEW</b></a></td><td>1.4 GB</td></tr>
      <tr class="row"><td>TV</td><td><a href="/b">Second</a></td><td>700 MB</td></tr>
      <tr class="head"><td>Size</td><td>x</td><td>y</td></tr>
    </table>"#;

    #[test]
    fn plain_selectors_contains_and_has() {
        let page = Html::parse_document(PAGE);
        let root = page.root_element();
        assert_eq!(select_all(root, "tr.row").len(), 2);
        assert_eq!(select_all(root, "tr.row, tr.head").len(), 3);
        let tv = select_all(root, r#"tr:contains("TV") td:nth-child(2) a"#);
        assert_eq!(tv.len(), 1);
        assert_eq!(tv[0].value().attr("href"), Some("/b"));
        assert_eq!(select_all(root, r#"td:contains("Size")"#).len(), 1);
        assert_eq!(select_all(root, "tr:has(b)").len(), 1);
        assert_eq!(select_all(root, r#"a:contains("First")"#).len(), 1);
        assert!(select_all(root, "a[[broken").is_empty());
    }

    #[test]
    fn text_can_leave_parts_out() {
        let page = Html::parse_document(PAGE);
        let link = select_all(page.root_element(), "tr.row a")[0];
        assert_eq!(text_without(link, None), "First NEW");
        assert_eq!(text_without(link, Some("b")).trim(), "First");
    }
}
