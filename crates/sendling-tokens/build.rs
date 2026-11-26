//! Generates `$OUT_DIR/tokens.rs` from `tokens.json` (DTCG format), the
//! single source of the design tokens. References (`{group.token}`) are
//! resolved here, so the Rust side only sees final values.

use std::fmt::Write as _;
use std::path::Path;

use serde_json::{Map, Value};

const SOURCE: &str = "tokens.json";

fn main() {
    println!("cargo::rerun-if-changed={SOURCE}");
    let text = std::fs::read_to_string(SOURCE).expect("tokens.json is readable");
    let root: Value = serde_json::from_str(&text).expect("tokens.json is valid JSON");
    let mut out = String::from("// @generated from tokens.json by build.rs; do not edit.\n\n");

    emit_colors(&root, &mut out);
    emit_themes(&root, &mut out);
    emit_dimensions(
        &root,
        "space",
        "S",
        "Spacing scale, in logical pixels.",
        &mut out,
    );
    emit_dimensions(
        &root,
        "radius",
        "",
        "Corner radii, in logical pixels.",
        &mut out,
    );
    emit_font(&root, &mut out);
    emit_motion(&root, &mut out);

    let dest = Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("tokens.rs");
    std::fs::write(dest, out).expect("OUT_DIR is writable");
}

fn group<'a>(value: &'a Value, path: &[&str]) -> &'a Map<String, Value> {
    path.iter()
        .fold(value, |v, key| &v[*key])
        .as_object()
        .unwrap_or_else(|| panic!("tokens.json has no group {}", path.join(".")))
}

/// The tokens of a group, in file order, skipping `$`-prefixed metadata.
fn tokens(map: &Map<String, Value>) -> impl Iterator<Item = (&String, &Value)> {
    map.iter().filter(|(key, _)| !key.starts_with('$'))
}

fn description(token: &Value) -> Option<&str> {
    token["$description"].as_str()
}

/// The final value of a token, following `{a.b.c}` references.
fn resolve<'a>(root: &'a Value, token: &'a Value) -> &'a Value {
    let value = &token["$value"];
    match value.as_str() {
        Some(reference) if reference.starts_with('{') && reference.ends_with('}') => {
            let path: Vec<&str> = reference[1..reference.len() - 1].split('.').collect();
            let target = path.iter().fold(root, |v, key| &v[*key]);
            assert!(!target.is_null(), "unresolved reference {reference}");
            resolve(root, target)
        }
        _ => value,
    }
}

/// `ember-deep` → `EMBER_DEEP`; keys starting with a digit get `prefix`.
fn constant(key: &str, prefix: &str) -> String {
    let name = key.replace('-', "_").to_uppercase();
    let name = name.replace("2XL", "XXL");
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("{prefix}{name}")
    } else {
        name
    }
}

fn rgb(hex: &str) -> String {
    let hex = hex.trim_start_matches('#');
    assert_eq!(hex.len(), 6, "colours are #RRGGBB, got #{hex}");
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex colour");
    format!(
        "Rgb::new(0x{:02X}, 0x{:02X}, 0x{:02X})",
        byte(0),
        byte(2),
        byte(4)
    )
}

fn doc(out: &mut String, indent: &str, text: Option<&str>) {
    if let Some(text) = text {
        let _ = writeln!(out, "{indent}/// {text}");
    }
}

fn emit_colors(root: &Value, out: &mut String) {
    out.push_str("/// Colour primitives. Prefer [`Theme`] in UI code.\npub mod color {\n");
    for (name, members) in tokens(group(root, &["color"])) {
        let _ = writeln!(
            out,
            "\n    pub mod {} {{\n        use crate::Rgb;\n",
            name.replace('-', "_")
        );
        for (key, token) in tokens(members.as_object().expect("colour group")) {
            doc(out, "        ", description(token));
            let hex = resolve(root, token).as_str().expect("colour value");
            let _ = writeln!(
                out,
                "        pub const {}: Rgb = {};",
                constant(key, "N"),
                rgb(hex)
            );
        }
        out.push_str("    }\n");
    }
    out.push_str("}\n\n");
}

fn emit_themes(root: &Value, out: &mut String) {
    let themes = group(root, &["theme"]);
    let light = themes["light"].as_object().expect("theme.light");
    let fields: Vec<&String> = tokens(light).map(|(k, _)| k).collect();

    out.push_str("/// Semantic colours of one theme. Every theme has every role.\n");
    out.push_str("#[derive(Debug, Clone, Copy, PartialEq, Eq)]\npub struct Theme {\n");
    for (key, token) in tokens(light) {
        doc(out, "    ", description(token));
        let _ = writeln!(out, "    pub {}: Rgb,", key.replace('-', "_"));
    }
    out.push_str("}\n");

    for (name, theme) in tokens(themes) {
        let theme = theme.as_object().expect("theme");
        let keys: Vec<&String> = tokens(theme).map(|(k, _)| k).collect();
        assert_eq!(
            keys, fields,
            "theme.{name} must define the same roles as theme.light, in order"
        );
        let _ = writeln!(
            out,
            "\n/// The {name} theme.\npub const {}: Theme = Theme {{",
            constant(name, "")
        );
        for (key, token) in tokens(theme) {
            let hex = resolve(root, token).as_str().expect("colour value");
            let _ = writeln!(out, "    {}: {},", key.replace('-', "_"), rgb(hex));
        }
        out.push_str("};\n");
    }
    out.push('\n');
}

fn px(value: &Value) -> String {
    let text = value.as_str().expect("dimension");
    let number: f32 = text
        .trim_end_matches("px")
        .parse()
        .expect("dimension in px");
    format!("{number:?}")
}

fn emit_dimensions(root: &Value, name: &str, prefix: &str, docs: &str, out: &mut String) {
    let _ = writeln!(out, "/// {docs}\npub mod {name} {{");
    for (key, token) in tokens(group(root, &[name])) {
        doc(out, "    ", description(token));
        let _ = writeln!(
            out,
            "    pub const {}: f32 = {};",
            constant(key, prefix),
            px(resolve(root, token))
        );
    }
    out.push_str("}\n\n");
}

fn emit_font(root: &Value, out: &mut String) {
    out.push_str("/// Typography.\npub mod font {\n");
    for (key, token) in tokens(group(root, &["font", "family"])) {
        doc(out, "    ", description(token));
        let family = resolve(root, token).as_str().expect("font family");
        let _ = writeln!(
            out,
            "    pub const FAMILY_{}: &str = {family:?};",
            constant(key, "")
        );
    }
    out.push_str("\n    /// Font sizes, in logical pixels.\n    pub mod size {\n");
    for (key, token) in tokens(group(root, &["font", "size"])) {
        let _ = writeln!(
            out,
            "        pub const {}: f32 = {};",
            constant(key, ""),
            px(resolve(root, token))
        );
    }
    out.push_str("    }\n\n    /// Font weights (CSS scale).\n    pub mod weight {\n");
    for (key, token) in tokens(group(root, &["font", "weight"])) {
        let weight = resolve(root, token).as_u64().expect("font weight");
        let _ = writeln!(
            out,
            "        pub const {}: u16 = {weight};",
            constant(key, "")
        );
    }
    out.push_str("    }\n}\n\n");
}

fn emit_motion(root: &Value, out: &mut String) {
    out.push_str("/// Motion: durations and cubic-bezier easings `[x1, y1, x2, y2]`.\npub mod motion {\n    use std::time::Duration;\n\n");
    for (key, token) in tokens(group(root, &["motion", "duration"])) {
        let text = resolve(root, token).as_str().expect("duration");
        let ms: u64 = text.trim_end_matches("ms").parse().expect("duration in ms");
        let _ = writeln!(
            out,
            "    pub const {}: Duration = Duration::from_millis({ms});",
            constant(key, "")
        );
    }
    out.push('\n');
    for (key, token) in tokens(group(root, &["motion", "easing"])) {
        let points: Vec<String> = resolve(root, token)
            .as_array()
            .expect("cubic bezier")
            .iter()
            .map(|p| format!("{:?}", p.as_f64().expect("number")))
            .collect();
        let _ = writeln!(
            out,
            "    pub const EASE_{}: [f32; 4] = [{}];",
            constant(key, ""),
            points.join(", ")
        );
    }
    out.push_str("}\n");
}
