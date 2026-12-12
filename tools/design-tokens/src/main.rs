//! design-tokens: reads the web app's theme (web/src/index.css, web/src/color-schemes.css and the
//! scheme list) and writes docs/streaming/design-tokens.json with every colour resolved to a final
//! value (OKLCH and sRGB hex), the radii in rem and points, and the font.
//!
//!   design-tokens [REPO]           write the file (REPO: the repository folder, default ".")
//!   design-tokens [REPO] --check   fail when the file is not what the theme gives now
//!
//! A client in Swift, Kotlin, C# or BrightScript reads the hex values; `color-mix(in oklab, …)` is
//! worked out here as the browser does (mixed in OKLab, then to sRGB, clipped to the sRGB range).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Map, Value, json};

/// A colour in OKLab with its alpha.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Lab {
    l: f64,
    a: f64,
    b: f64,
    alpha: f64,
}

fn number(s: &str, percent_of: f64) -> Option<f64> {
    let s = s.trim();
    if s == "none" {
        return Some(0.0);
    }
    match s.strip_suffix('%') {
        Some(p) => p.parse::<f64>().ok().map(|v| v / 100.0 * percent_of),
        None => s.parse().ok(),
    }
}

/// `oklch(L C H)` or `oklch(L C H / A)`.
fn oklch(s: &str) -> Option<Lab> {
    let inner = s.trim().strip_prefix("oklch(")?.strip_suffix(')')?;
    let (lch, alpha) = match inner.split_once('/') {
        Some((lch, a)) => (lch, number(a, 1.0)?),
        None => (inner, 1.0),
    };
    let parts: Vec<&str> = lch.split_whitespace().collect();
    let [l, c, h] = parts[..] else { return None };
    let (l, c, h) = (number(l, 1.0)?, number(c, 0.4)?, number(h, 1.0)?);
    let (sin, cos) = h.to_radians().sin_cos();
    Some(Lab { l, a: c * cos, b: c * sin, alpha })
}

/// Split at commas that are not inside brackets.
fn top_level_commas(s: &str) -> Vec<&str> {
    let (mut depth, mut start, mut out) = (0, 0, Vec::new());
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

/// A colour and its share in a `color-mix`: "oklch(…) 35%".
fn mix_part(s: &str) -> Option<(Lab, Option<f64>)> {
    let s = s.trim();
    let close = s.rfind(')')?;
    let colour = colour(&s[..=close])?;
    let rest = s[close + 1..].trim();
    let share = if rest.is_empty() { None } else { Some(number(rest, 1.0)?) };
    Some((colour, share))
}

/// `color-mix(in oklab, X p%, Y [q%])`, mixed as CSS Color 5 says (shares normalised).
fn colour(s: &str) -> Option<Lab> {
    let s = s.trim();
    if s.starts_with("oklch(") {
        return oklch(s);
    }
    let inner = s.strip_prefix("color-mix(")?.strip_suffix(')')?;
    let parts = top_level_commas(inner);
    let [space, x, y] = parts[..] else { return None };
    if space.trim() != "in oklab" {
        return None;
    }
    let (x, p) = mix_part(x)?;
    let (y, q) = mix_part(y)?;
    let (p, q) = match (p, q) {
        (Some(p), Some(q)) => (p / (p + q), q / (p + q)),
        (Some(p), None) => (p, 1.0 - p),
        (None, Some(q)) => (1.0 - q, q),
        (None, None) => (0.5, 0.5),
    };
    // Premultiplied by alpha, as the browser mixes.
    let alpha = x.alpha * p + y.alpha * q;
    let un = |vx: f64, vy: f64| if alpha > 0.0 { (vx * x.alpha * p + vy * y.alpha * q) / alpha } else { 0.0 };
    Some(Lab { l: un(x.l, y.l), a: un(x.a, y.a), b: un(x.b, y.b), alpha })
}

/// OKLab to sRGB 0..1 (clipped), by Björn Ottosson's matrices.
fn srgb(c: Lab) -> [f64; 3] {
    let l_ = c.l + 0.396_337_777_4 * c.a + 0.215_803_757_3 * c.b;
    let m_ = c.l - 0.105_561_345_8 * c.a - 0.063_854_172_8 * c.b;
    let s_ = c.l - 0.089_484_177_5 * c.a - 1.291_485_548 * c.b;
    let (l, m, s) = (l_.powi(3), m_.powi(3), s_.powi(3));
    let lin = [
        4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
        -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
        -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s,
    ];
    lin.map(|v| {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
    })
}

fn hex(c: Lab) -> String {
    let [r, g, b] = srgb(c).map(|v| (v * 255.0).round() as u8);
    if c.alpha < 1.0 {
        format!("#{r:02x}{g:02x}{b:02x}{:02x}", (c.alpha * 255.0).round() as u8)
    } else {
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

fn oklch_text(c: Lab) -> String {
    let chroma = (c.a * c.a + c.b * c.b).sqrt();
    let hue = if chroma < 1e-4 { 0.0 } else { c.b.atan2(c.a).to_degrees().rem_euclid(360.0) };
    let base = format!("oklch({:.4} {:.4} {:.2})", c.l, chroma, hue);
    if c.alpha < 1.0 { format!("{} / {:.2})", base.trim_end_matches(')'), c.alpha) } else { base }
}

/// The rule blocks of a style sheet: selector (or at-rule) and its `--name: value` lines. Nested
/// blocks (`@layer base { body { … } }`) are skipped; they hold no tokens.
fn blocks(css: &str) -> Vec<(String, BTreeMap<String, String>)> {
    let mut out = Vec::new();
    let css = strip_comments(css);
    let mut rest = css.as_str();
    while let Some(open) = rest.find('{') {
        let selector = rest[..open].rsplit([';', '}']).next().unwrap_or("").trim().to_string();
        let mut depth = 0;
        let mut end = open;
        for (i, ch) in rest[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = &rest[open + 1..end];
        let mut vars = BTreeMap::new();
        if !body.contains('{') {
            for decl in body.split(';') {
                if let Some((name, value)) = decl.trim().split_once(':')
                    && let Some(name) = name.trim().strip_prefix("--")
                {
                    vars.insert(name.to_string(), value.trim().to_string());
                }
            }
        }
        out.push((selector, vars));
        rest = &rest[end + 1..];
    }
    out
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start..].find("*/").map_or("", |end| &rest[start + end + 2..]);
    }
    out.push_str(rest);
    out
}

/// `{ name: 'red', label: 'Red', swatch: 'oklch(…)' }` lines of web/src/lib/color-schemes.ts.
fn scheme_list(ts: &str) -> Vec<(String, String, String)> {
    let field = |line: &str, key: &str| {
        let start = line.find(&format!("{key}: '"))? + key.len() + 3;
        let end = line[start..].find('\'')? + start;
        Some(line[start..end].to_string())
    };
    ts.lines().filter_map(|l| Some((field(l, "name")?, field(l, "label")?, field(l, "swatch")?))).collect()
}

fn resolved(vars: &BTreeMap<String, String>) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    for (name, value) in vars {
        if name == "radius" {
            continue;
        }
        let c = colour(value).ok_or_else(|| format!("--{name}: cannot read {value}"))?;
        out.insert(name.clone(), json!({"hex": hex(c), "oklch": oklch_text(c)}));
    }
    Ok(out)
}

fn rem(value: &str) -> Option<f64> {
    value.trim().strip_suffix("rem")?.parse().ok()
}

fn make(repo: &Path) -> Result<Value, String> {
    let read = |p: &str| std::fs::read_to_string(repo.join(p)).map_err(|e| format!("{p}: {e}"));
    let index = blocks(&read("web/src/index.css")?);
    let schemes_css = blocks(&read("web/src/color-schemes.css")?);
    let list = scheme_list(&read("web/src/lib/color-schemes.ts")?);
    let default_scheme = read("web/src/lib/color-scheme.ts")?
        .lines()
        .find_map(|l| l.trim().strip_prefix("const DEFAULT: ColorScheme = '")?.strip_suffix('\'').map(str::to_string))
        .ok_or("no DEFAULT in color-scheme.ts")?;

    // The base values; a later block of the same selector wins, as in CSS.
    let mut base_light = BTreeMap::new();
    let mut base_dark = BTreeMap::new();
    let mut theme = BTreeMap::new();
    for (selector, vars) in &index {
        match selector.as_str() {
            ":root" => base_light.extend(vars.clone()),
            ".dark" => base_dark.extend(vars.clone()),
            "@theme inline" => theme.extend(vars.clone()),
            _ => {}
        }
    }
    let radius = base_light.get("radius").and_then(|v| rem(v)).ok_or("no --radius in :root")?;
    let mut radii = Map::new();
    radii.insert("base".into(), json!({"rem": radius, "points": radius * 16.0}));
    for (name, value) in &theme {
        let Some(size) = name.strip_prefix("radius-") else { continue };
        let factor = if value.trim() == "var(--radius)" {
            1.0
        } else {
            value
                .trim()
                .strip_prefix("calc(var(--radius) * ")
                .and_then(|v| v.strip_suffix(')'))
                .and_then(|v| v.parse::<f64>().ok())
                .ok_or_else(|| format!("--{name}: cannot read {value}"))?
        };
        let r = (radius * factor * 1000.0).round() / 1000.0;
        radii.insert(size.to_string(), json!({"rem": r, "points": (r * 16.0 * 100.0).round() / 100.0}));
    }

    let mut schemes = Vec::new();
    for (name, label, swatch) in &list {
        let light_sel = format!(":root[data-color=\"{name}\"]");
        let dark_sel = format!(":root[data-color=\"{name}\"].dark");
        let mut light = base_light.clone();
        let mut dark = base_light.clone();
        dark.extend(base_dark.clone());
        for (selector, vars) in &schemes_css {
            if *selector == light_sel {
                light.extend(vars.clone());
            } else if *selector == dark_sel {
                dark.extend(vars.clone());
            }
        }
        let swatch = colour(swatch).ok_or_else(|| format!("{name}: cannot read the swatch {swatch}"))?;
        schemes.push(json!({
            "name": name,
            "label": label,
            "swatch": {"hex": hex(swatch), "oklch": oklch_text(swatch)},
            "light": resolved(&light)?,
            "dark": resolved(&dark)?,
        }));
    }
    let font = theme.get("font-sans").cloned().unwrap_or_default();
    let family =
        font.split(',').next().unwrap_or("").trim().trim_matches('\'').trim_end_matches(" Variable").to_string();
    Ok(json!({
        "about": "Made by tools/design-tokens from web/src/index.css, web/src/color-schemes.css and web/src/lib/color-schemes.ts. Do not change by hand: change the web app's theme and run the tool. Colours: hex is sRGB (8 digits when not opaque), oklch the exact value. Points: 1 rem = 16.",
        "defaultScheme": default_scheme,
        "defaultMode": "dark",
        "font": {"family": family, "variable": font.contains("Variable"), "fallback": "sans-serif", "features": ["ss01", "cv11"]},
        "radius": radii,
        "icons": "Lucide",
        "schemes": schemes,
    }))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let check = args.iter().any(|a| a == "--check");
    let repo = args.iter().find(|a| !a.starts_with("--")).map_or_else(|| PathBuf::from("."), PathBuf::from);
    let out = repo.join("docs/streaming/design-tokens.json");
    let tokens = match make(&repo) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("design-tokens: {e}");
            return ExitCode::FAILURE;
        }
    };
    let text = serde_json::to_string_pretty(&tokens).expect("json") + "\n";
    if check {
        if std::fs::read_to_string(&out).ok().as_deref() == Some(text.as_str()) {
            return ExitCode::SUCCESS;
        }
        eprintln!("design-tokens: {} is not what the theme gives now; run the tool", out.display());
        return ExitCode::FAILURE;
    }
    if let Err(e) = std::fs::write(&out, text) {
        eprintln!("design-tokens: {}: {e}", out.display());
        return ExitCode::FAILURE;
    }
    println!("wrote {}", out.display());
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours() {
        // White, black and a Tailwind red, against their known sRGB values.
        assert_eq!(hex(oklch("oklch(1 0 0)").unwrap()), "#ffffff");
        assert_eq!(hex(oklch("oklch(0 0 0)").unwrap()), "#000000");
        assert_eq!(hex(oklch("oklch(63.7% 0.237 25.331)").unwrap()), "#fb2c36");
        assert_eq!(hex(oklch("oklch(1 0 0 / 10%)").unwrap()), "#ffffff1a");
        // Half white and half black in OKLab is L 0.5.
        let mid = colour("color-mix(in oklab, oklch(1 0 0) 50%, oklch(0 0 0))").unwrap();
        assert!((mid.l - 0.5).abs() < 1e-9);
        let red = colour("color-mix(in oklab, oklch(63.7% 0.237 25.331) 100%, oklch(1 0 0))").unwrap();
        assert_eq!(hex(red), "#fb2c36");
    }

    #[test]
    fn reads_blocks() {
        let css = "/* x */ :root { --a: oklch(1 0 0); --radius: 0.8rem; } @layer base { body { color: red; } } .dark { --a: oklch(0 0 0); }";
        let b = blocks(css);
        assert_eq!(b[0].0, ":root");
        assert_eq!(b[0].1["radius"], "0.8rem");
        assert_eq!(b.last().unwrap().0, ".dark");
    }
}
