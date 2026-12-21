//! The small template language of indexer definitions: `{{ .Keywords }}`,
//! `{{ if .Config.freeleech }}1{{ else }}0{{ end }}`, `{{ re_replace .Keywords "a" "b" }}`,
//! `{{ range .Categories }}c{{.}}=1&{{ end }}`.

use std::collections::BTreeMap;

/// A value a template can see: text, or a list of texts (the chosen categories).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(String),
    List(Vec<String>),
}

impl Value {
    fn text(&self) -> String {
        match self {
            Value::Text(text) => text.clone(),
            Value::List(list) => list.join(","),
        }
    }

    fn is_set(&self) -> bool {
        match self {
            Value::Text(text) => !text.is_empty(),
            Value::List(list) => !list.is_empty(),
        }
    }
}

/// The names a template can use, such as `.Keywords` and `.Config.sort`. A name that is not
/// there is empty text.
#[derive(Debug, Clone, Default)]
pub struct Variables(pub BTreeMap<String, Value>);

impl Variables {
    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        self.0.insert(name.to_string(), Value::Text(value.into()));
    }

    pub fn set_list(&mut self, name: &str, list: Vec<String>) {
        self.0.insert(name.to_string(), Value::List(list));
    }

    pub fn get(&self, name: &str) -> String {
        self.0.get(name).map(Value::text).unwrap_or_default()
    }

    fn value(&self, name: &str) -> Value {
        self.0.get(name).cloned().unwrap_or(Value::Text(String::new()))
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Text(String),
    /// What stands between `{{` and `}}`, trimmed.
    Action(String),
}

fn tokens(template: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        if open > 0 {
            out.push(Token::Text(rest[..open].to_string()));
        }
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            out.push(Token::Text(rest[open..].to_string()));
            return out;
        };
        out.push(Token::Action(after[..close].trim_matches(|c: char| c == '-' || c.is_whitespace()).to_string()));
        rest = &after[close + 2..];
    }
    if !rest.is_empty() {
        out.push(Token::Text(rest.to_string()));
    }
    out
}

/// The words of an action: names, quoted texts and groups in round brackets.
fn words(action: &str) -> Vec<String> {
    let chars: Vec<char> = action.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            c if c.is_whitespace() => i += 1,
            '"' | '`' => {
                let quote = chars[i];
                let mut text = String::from('"');
                i += 1;
                while i < chars.len() && chars[i] != quote {
                    if quote == '"' && chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                        text.push(match chars[i] {
                            'n' => '\n',
                            't' => '\t',
                            other => other,
                        });
                    } else {
                        text.push(chars[i]);
                    }
                    i += 1;
                }
                i += 1;
                out.push(text);
            }
            '(' => {
                let mut depth = 1;
                let start = i + 1;
                i += 1;
                while i < chars.len() && depth > 0 {
                    match chars[i] {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
                let inner: String = chars[start..i.saturating_sub(1).max(start)].iter().collect();
                out.push(format!("({inner}"));
            }
            _ => {
                let start = i;
                while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '(' {
                    i += 1;
                }
                out.push(chars[start..i].iter().collect());
            }
        }
    }
    out
}

/// Work out one expression: a name, a quoted text, or a function with its arguments.
fn evaluate(expression: &str, variables: &Variables, dot: Option<&str>) -> Value {
    let parts = words(expression);
    let Some(first) = parts.first() else { return Value::Text(String::new()) };
    let argument = |index: usize| -> Value {
        match parts.get(index) {
            Some(word) => single(word, variables, dot),
            None => Value::Text(String::new()),
        }
    };
    match first.as_str() {
        "and" => {
            // The first empty argument, else the last one.
            let mut last = Value::Text(String::new());
            for index in 1..parts.len() {
                last = argument(index);
                if !last.is_set() {
                    return last;
                }
            }
            last
        }
        "or" => {
            let mut last = Value::Text(String::new());
            for index in 1..parts.len() {
                last = argument(index);
                if last.is_set() {
                    return last;
                }
            }
            last
        }
        "not" => Value::Text(if argument(1).is_set() { String::new() } else { "True".into() }),
        "eq" | "ne" => {
            let same = argument(1).text() == argument(2).text();
            Value::Text(if same == (first == "eq") { "True".into() } else { String::new() })
        }
        "join" => match argument(1) {
            Value::List(list) => Value::Text(list.join(&argument(2).text())),
            text => text,
        },
        "re_replace" => {
            let (text, pattern, replacement) = (argument(1).text(), argument(2).text(), argument(3).text());
            Value::Text(crate::filters::regex_replace(&text, &pattern, &replacement))
        }
        _ if parts.len() == 1 => single(first, variables, dot),
        _ => Value::Text(String::new()),
    }
}

fn single(word: &str, variables: &Variables, dot: Option<&str>) -> Value {
    if let Some(text) = word.strip_prefix('"') {
        Value::Text(text.to_string())
    } else if let Some(inner) = word.strip_prefix('(') {
        evaluate(inner, variables, dot)
    } else if word == "." {
        Value::Text(dot.unwrap_or_default().to_string())
    } else if word.starts_with('.') {
        variables.value(word)
    } else {
        // A bare number or word stands for itself.
        Value::Text(word.to_string())
    }
}

/// Fill in a template. Unknown names are empty; a template that is cut off is given as far as it goes.
pub fn render(template: &str, variables: &Variables) -> String {
    if !template.contains("{{") {
        return template.to_string();
    }
    let all = tokens(template);
    let mut out = String::new();
    render_block(&all, &mut 0, variables, None, &mut out, true);
    out
}

#[derive(PartialEq, Eq)]
enum BlockStop<'a> {
    End,
    Else,
    ElseIf(&'a str),
}

/// Render tokens from `*at` until an `end`, `else`, or `else if` of this level.
fn render_block<'a>(
    all: &'a [Token],
    at: &mut usize,
    variables: &Variables,
    dot: Option<&str>,
    out: &mut String,
    active: bool,
) -> Option<BlockStop<'a>> {
    while *at < all.len() {
        let token = &all[*at];
        *at += 1;
        match token {
            Token::Text(text) => {
                if active {
                    out.push_str(text);
                }
            }
            Token::Action(action) => {
                if action == "end" {
                    return Some(BlockStop::End);
                } else if action == "else" {
                    return Some(BlockStop::Else);
                } else if let Some(condition) = action.strip_prefix("else if ") {
                    return Some(BlockStop::ElseIf(condition));
                } else if let Some(condition) = action.strip_prefix("if ") {
                    let mut branch_taken = active && evaluate(condition, variables, dot).is_set();
                    let mut stopped = render_block(all, at, variables, dot, out, branch_taken);
                    while let Some(BlockStop::ElseIf(next_cond)) = stopped {
                        let take_this = active && !branch_taken && evaluate(next_cond, variables, dot).is_set();
                        if take_this {
                            branch_taken = true;
                        }
                        stopped = render_block(all, at, variables, dot, out, take_this);
                    }
                    if stopped == Some(BlockStop::Else) {
                        render_block(all, at, variables, dot, out, active && !branch_taken);
                    }
                } else if let Some(list) = action.strip_prefix("range ") {
                    let items = match evaluate(list, variables, dot) {
                        Value::List(items) => items,
                        Value::Text(text) if text.is_empty() => vec![],
                        Value::Text(text) => vec![text],
                    };
                    let start = *at;
                    if items.is_empty() || !active {
                        render_block(all, at, variables, dot, out, false);
                    } else {
                        for item in &items {
                            *at = start;
                            render_block(all, at, variables, Some(item), out, true);
                        }
                    }
                } else if active {
                    out.push_str(&evaluate(action, variables, dot).text());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> Variables {
        let mut v = Variables::default();
        v.set(".Keywords", "frieren 12");
        v.set(".Config.sort", "seeders");
        v.set(".Config.freeleech", "");
        v.set(".True", "True");
        v.set_list(".Categories", vec!["1".into(), "5".into()]);
        v
    }

    #[test]
    fn names_ifs_ranges_and_functions() {
        let v = vars();
        assert_eq!(render("/search?q={{ .Keywords }}&s={{ .Config.sort }}", &v), "/search?q=frieren 12&s=seeders");
        assert_eq!(render("{{ if .Config.freeleech }}free{{ else }}all{{ end }}", &v), "all");
        assert_eq!(render("{{ if .Keywords }}{{ .Keywords }}{{ else }}x{{ end }}!", &v), "frieren 12!");
        assert_eq!(render("{{ range .Categories }}c{{.}}=1&{{ end }}", &v), "c1=1&c5=1&");
        assert_eq!(render("{{ join .Categories \",\" }}", &v), "1,5");
        assert_eq!(render("{{ re_replace .Keywords \"\\\\s+\" \"+\" }}", &v), "frieren+12");
        assert_eq!(render("{{ or .Config.freeleech .Config.sort }}", &v), "seeders");
        assert_eq!(render("{{ if eq .Config.sort \"seeders\" }}y{{ else }}n{{ end }}", &v), "y");
        assert_eq!(render("{{ if and (.Keywords) (ne .Config.sort \"x\") }}y{{ end }}", &v), "y");
        assert_eq!(render("{{ if .Missing }}a{{ else }}{{ if .Keywords }}b{{ end }}{{ end }}", &v), "b");
        assert_eq!(render("{{ if .Missing }}a{{ else if eq .Config.sort \"seeders\" }}b{{ else }}c{{ end }}", &v), "b");
        assert_eq!(render("{{ if .Keywords }}first{{ else if .True }}second{{ else }}third{{ end }}", &v), "first");
        assert_eq!(render("no template", &v), "no template");
    }
}
