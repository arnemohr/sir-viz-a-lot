//! 009-T2.2 — the pattern manifest: line annotations inside the `.wgsl`
//! file (spec D6). One parser for built-ins and user files.
//!
//! ```text
//! // @pattern <id> "<Name>"
//! // @description <free text>
//! // @param <key> "<Label>" <min> <max> <default> [unit] [choices=a|b|c]   (≤ 16, in order)
//! // @palette <palette id>
//! ```
//!
//! Param `i` (declaration order) is `params[i / 4][i % 4]` in the uniform,
//! read in WGSL as `param(i)`. Lines are 1-based, in the *user* file.
//!
//! 009-T5.2 — `choices=a|b|c` (or `choices="Slow fade|Hard cut"` for labels
//! with spaces) makes a categorical param, drawn as a combo: choice `i` is
//! the value `min + i`, so `min`/`max`/`default` must be whole numbers and
//! the list must have exactly `max − min + 1` entries. The uniform always
//! receives the rounded value.

use std::fmt;

/// Maximum params per pattern — `PatternUniform.params` is `array<vec4, 4>`.
pub const MAX_PARAMS: usize = 16;

/// One `@param` line.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamSpec {
    pub key: String,
    pub label: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: String,
    /// 009-T5.2 — `choices=` labels; empty = a continuous slider.
    pub choices: Vec<String>,
}

impl ParamSpec {
    /// The choice index `v` selects, when this is a choice param.
    pub fn choice_index(&self, v: f32) -> Option<usize> {
        crate::rig::effects::choice_index(self.min, self.choices.len(), v)
    }

    /// The value choice `i` stands for.
    pub fn choice_value(&self, i: usize) -> f32 {
        self.min + i as f32
    }
}

/// A parsed pattern file: manifest plus the user source (without prelude).
#[derive(Debug, Clone, PartialEq)]
pub struct PatternDef {
    pub id: String,
    pub name: String,
    pub description: String,
    pub params: Vec<ParamSpec>,
    /// `@palette` id; `None` → the layer keeps whatever palette it has.
    pub palette: Option<String>,
    /// The author's WGSL, exactly as read (the prelude/entry are added by
    /// `assemble::assemble_pattern`).
    pub source: String,
}

impl PatternDef {
    /// The 16 uniform slots for `values`: declared params in order, missing
    /// keys at their default, every value clamped to its range; unused
    /// slots `0`.
    pub fn param_array(&self, values: &std::collections::HashMap<String, f32>) -> [f32; 16] {
        self.param_array_with(|key| values.get(key).copied())
    }

    /// 009-T5.4a — [`PatternDef::param_array`] over the layer's
    /// `Modulator` params, each evaluated at the frame's clock reading
    /// (`PatternFrame::time_sample`). Allocation-free: modulators are
    /// resolved straight into the 16 slots.
    pub fn param_array_mod(
        &self,
        values: &crate::modulators::ModParams,
        sample: crate::modulators::TimeSample,
    ) -> [f32; 16] {
        self.param_array_with(|key| values.get(key).map(|m| m.value_at(sample)))
    }

    fn param_array_with(&self, lookup: impl Fn(&str) -> Option<f32>) -> [f32; 16] {
        let mut out = [0.0; MAX_PARAMS];
        for (slot, p) in out.iter_mut().zip(&self.params) {
            let v = lookup(&p.key).unwrap_or(p.default);
            let v = if v.is_finite() {
                v.clamp(p.min, p.max)
            } else {
                p.default
            };
            *slot = if p.choices.is_empty() { v } else { v.round() };
        }
        out
    }

    /// Every declared param at its default — the map a freshly picked
    /// pattern starts from.
    pub fn default_params(&self) -> std::collections::HashMap<String, f32> {
        self.params
            .iter()
            .map(|p| (p.key.clone(), p.default))
            .collect()
    }

    /// [`PatternDef::default_params`] as static modulators — the v19
    /// shape a freshly picked Pattern layer stores.
    pub fn default_mod_params(&self) -> crate::modulators::ModParams {
        self.params
            .iter()
            .map(|p| {
                (
                    p.key.clone(),
                    crate::modulators::Modulator::Static(p.default),
                )
            })
            .collect()
    }

    pub fn param(&self, key: &str) -> Option<&ParamSpec> {
        self.params.iter().find(|p| p.key == key)
    }
}

/// A manifest problem, with the 1-based user-file line it was found on
/// (`0` for whole-file problems such as a missing `@pattern`).
#[derive(Debug, Clone, PartialEq)]
pub struct ManifestError {
    pub line: usize,
    pub msg: String,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "{}", self.msg)
        } else {
            write!(f, "line {}: {}", self.line, self.msg)
        }
    }
}

impl std::error::Error for ManifestError {}

fn err(line: usize, msg: impl Into<String>) -> ManifestError {
    ManifestError {
        line,
        msg: msg.into(),
    }
}

/// `id` / `key` charset: ASCII letters, digits, `_`, `-`; non-empty.
fn valid_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Split `rest` into `(quoted, remainder)`; `rest` must start with `"`.
fn take_quoted(rest: &str) -> Option<(&str, &str)> {
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some((&rest[..end], rest[end + 1..].trim_start()))
}

fn take_word(rest: &str) -> (&str, &str) {
    let rest = rest.trim_start();
    match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], rest[i..].trim_start()),
        None => (rest, ""),
    }
}

/// The words after `@param … <default>`: an optional unit and an optional
/// `choices=a|b|c` / `choices="a b|c"`, in either order.
fn parse_param_tail(
    line: usize,
    key: &str,
    mut rest: &str,
) -> Result<(String, Vec<String>), ManifestError> {
    let mut unit = String::new();
    let mut choices: Vec<String> = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if let Some(list) = rest.strip_prefix("choices=") {
            if !choices.is_empty() {
                return Err(err(line, format!("@param {key}: duplicate choices=")));
            }
            let (list, tail) = if list.starts_with('"') {
                take_quoted(list)
                    .ok_or_else(|| err(line, format!("@param {key}: unterminated choices=\"…")))?
            } else {
                take_word(list)
            };
            choices = list.split('|').map(|c| c.trim().to_string()).collect();
            if choices.iter().any(String::is_empty) {
                return Err(err(line, format!("@param {key}: empty entry in choices=")));
            }
            rest = tail;
            continue;
        }
        let (w, tail) = take_word(rest);
        if !unit.is_empty() {
            return Err(err(line, format!("unexpected {w:?} after @param unit")));
        }
        unit = w.to_string();
        rest = tail;
    }
    Ok((unit, choices))
}

/// Parse `source` into a [`PatternDef`]. Annotations are `// @…` lines
/// anywhere in the file (conventionally at the top); any other comment or
/// code line is ignored by the manifest.
pub fn parse(source: &str) -> Result<PatternDef, ManifestError> {
    let mut id_name: Option<(String, String)> = None;
    let mut description = String::new();
    let mut params: Vec<ParamSpec> = Vec::new();
    let mut palette: Option<String> = None;

    for (i, raw) in source.lines().enumerate() {
        let line = i + 1;
        let Some(body) = raw.trim_start().strip_prefix("//") else {
            continue;
        };
        let Some(body) = body.trim_start().strip_prefix('@') else {
            continue;
        };
        let (tag, rest) = take_word(body);
        match tag {
            "pattern" => {
                if id_name.is_some() {
                    return Err(err(line, "duplicate @pattern"));
                }
                let (id, rest) = take_word(rest);
                if !valid_ident(id) {
                    return Err(err(
                        line,
                        format!("@pattern id {id:?} must be letters, digits, '_' or '-'"),
                    ));
                }
                let (name, tail) = take_quoted(rest)
                    .ok_or_else(|| err(line, "@pattern needs a quoted \"Name\" after the id"))?;
                if !tail.is_empty() {
                    return Err(err(
                        line,
                        format!("unexpected {tail:?} after @pattern name"),
                    ));
                }
                id_name = Some((id.to_string(), name.to_string()));
            }
            "description" => {
                if !description.is_empty() {
                    description.push(' ');
                }
                description.push_str(rest.trim());
            }
            "palette" => {
                if palette.is_some() {
                    return Err(err(line, "duplicate @palette"));
                }
                let (pid, tail) = take_word(rest);
                if !valid_ident(pid) || !tail.is_empty() {
                    return Err(err(line, "@palette takes one palette id"));
                }
                palette = Some(pid.to_string());
            }
            "param" => {
                if params.len() == MAX_PARAMS {
                    return Err(err(
                        line,
                        format!("more than {MAX_PARAMS} @param lines (the uniform holds 16)"),
                    ));
                }
                let (key, rest) = take_word(rest);
                if !valid_ident(key) {
                    return Err(err(
                        line,
                        format!("@param key {key:?} must be letters, digits, '_' or '-'"),
                    ));
                }
                if params.iter().any(|p| p.key == key) {
                    return Err(err(line, format!("duplicate @param key {key:?}")));
                }
                let (label, rest) = take_quoted(rest)
                    .ok_or_else(|| err(line, "@param needs a quoted \"Label\" after the key"))?;
                let mut nums = [0.0_f32; 3];
                let mut rest = rest;
                for (n, what) in nums.iter_mut().zip(["min", "max", "default"]) {
                    let (w, r) = take_word(rest);
                    *n = w
                        .parse::<f32>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .ok_or_else(|| {
                            err(line, format!("@param {key}: {what} {w:?} is not a number"))
                        })?;
                    rest = r;
                }
                let [min, max, default] = nums;
                if min > max {
                    return Err(err(line, format!("@param {key}: min {min} > max {max}")));
                }
                if !(min..=max).contains(&default) {
                    return Err(err(
                        line,
                        format!("@param {key}: default {default} outside {min}..{max}"),
                    ));
                }
                let (unit, choices) = parse_param_tail(line, key, rest)?;
                if !choices.is_empty() {
                    let whole = |v: f32| v.fract() == 0.0;
                    if !(whole(min) && whole(max) && whole(default)) {
                        return Err(err(
                            line,
                            format!(
                                "@param {key}: a choice param needs whole-number min/max/default"
                            ),
                        ));
                    }
                    let want = (max - min) as usize + 1;
                    if choices.len() != want {
                        return Err(err(
                            line,
                            format!(
                                "@param {key}: {} choices for {min}..{max} (needs {want})",
                                choices.len()
                            ),
                        ));
                    }
                }
                params.push(ParamSpec {
                    key: key.to_string(),
                    label: label.to_string(),
                    min,
                    max,
                    default,
                    unit,
                    choices,
                });
            }
            other => {
                return Err(err(line, format!("unknown annotation @{other}")));
            }
        }
    }

    let (id, name) = id_name.ok_or_else(|| err(0, "missing `// @pattern <id> \"<Name>\"`"))?;
    Ok(PatternDef {
        id,
        name,
        description,
        params,
        palette,
        source: source.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"// @pattern demo "Demo"
// @description First line.
// @description Second.
// @param speed "Speed" 0 2 0.1 cyc/s
// @param arms "Arms" 1 8 2
// @palette amber
fn pattern(p: PatternIn) -> vec4<f32> { return vec4<f32>(1.0); }
"#;

    #[test]
    fn parses_a_full_manifest() {
        let d = parse(OK).unwrap();
        assert_eq!(d.id, "demo");
        assert_eq!(d.name, "Demo");
        assert_eq!(d.description, "First line. Second.");
        assert_eq!(d.palette.as_deref(), Some("amber"));
        assert_eq!(d.params.len(), 2);
        assert_eq!(d.params[0].unit, "cyc/s");
        assert_eq!(d.params[1].unit, "");
        assert_eq!(d.params[1].default, 2.0);
        assert_eq!(d.source, OK);
    }

    #[test]
    fn param_array_orders_defaults_and_clamps() {
        let d = parse(OK).unwrap();
        let mut m = std::collections::HashMap::new();
        m.insert("arms".to_string(), 99.0);
        m.insert("unknown".to_string(), 5.0);
        let a = d.param_array(&m);
        assert_eq!(a[0], 0.1, "missing key → default");
        assert_eq!(a[1], 8.0, "clamped to max");
        assert!(a[2..].iter().all(|&v| v == 0.0));
        assert_eq!(d.default_params().len(), 2);
    }

    fn line_of(src: &str) -> usize {
        parse(src).unwrap_err().line
    }

    #[test]
    fn errors_carry_line_numbers() {
        let mut many = String::from("// @pattern x \"X\"\n");
        for i in 0..17 {
            many.push_str(&format!("// @param p{i} \"P\" 0 1 0\n"));
        }
        assert_eq!(line_of(&many), 18, ">16 params");
        assert!(parse(&many).unwrap_err().msg.contains("16"));

        let dup = "// @pattern x \"X\"\n// @param a \"A\" 0 1 0\n// @param a \"A\" 0 1 0\n";
        assert_eq!(line_of(dup), 3, "duplicate key");

        let minmax = "// @pattern x \"X\"\n\n// @param a \"A\" 2 1 1\n";
        assert_eq!(line_of(minmax), 3, "min > max");

        let def = "// @pattern x \"X\"\n// @param a \"A\" 0 1 3\n";
        assert_eq!(line_of(def), 2, "default out of range");
        assert!(parse(def).unwrap_err().msg.contains("outside"));

        let missing = "// @param a \"A\" 0 1 0\nfn pattern() {}\n";
        let e = parse(missing).unwrap_err();
        assert_eq!(e.line, 0, "missing @pattern is a whole-file error");
        assert!(e.msg.contains("@pattern"));

        assert_eq!(
            line_of("// @pattern x \"X\"\n// @param a \"A\" zero 1 0\n"),
            2
        );
        assert_eq!(line_of("// @pattern x \"X\"\n// @bogus\n"), 2);
        assert_eq!(line_of("// @pattern x X\n"), 1, "unquoted name");
        assert_eq!(line_of("// @pattern x \"X\"\n// @pattern y \"Y\"\n"), 2);
        assert_eq!(line_of("// @pattern bad/id \"X\"\n"), 1);
    }

    #[test]
    fn choices_parse_in_either_order_and_quoted() {
        let d = parse(
            "// @pattern x \"X\"\n\
             // @param sync \"Sync\" 0 4 0 choices=Free|1|2|4|8\n\
             // @param mode \"Mode\" 1 2 2 cyc choices=\"Slow fade|Hard cut\"\n\
             // @param lvl \"Level\" 0 1 0.5 dB\n",
        )
        .unwrap();
        assert_eq!(d.params[0].choices, ["Free", "1", "2", "4", "8"]);
        assert_eq!(d.params[0].unit, "");
        assert_eq!(d.params[1].choices, ["Slow fade", "Hard cut"]);
        assert_eq!(d.params[1].unit, "cyc");
        assert!(d.params[2].choices.is_empty());
        assert_eq!(d.params[1].choice_index(2.0), Some(1));
        assert_eq!(d.params[1].choice_value(0), 1.0);
        assert_eq!(d.params[1].choice_index(9.0), Some(1), "clamped");
        assert_eq!(d.params[2].choice_index(0.5), None);
        // The uniform receives the rounded choice value.
        let mut m = std::collections::HashMap::new();
        m.insert("sync".to_string(), 2.4);
        m.insert("lvl".to_string(), 0.4);
        let a = d.param_array(&m);
        assert_eq!(a[0], 2.0);
        assert_eq!(a[2], 0.4, "sliders are not rounded");
    }

    #[test]
    fn bad_choices_are_line_errors() {
        let e = parse("// @pattern x \"X\"\n// @param a \"A\" 0 2 0 choices=a|b\n").unwrap_err();
        assert_eq!(e.line, 2);
        assert!(e.msg.contains("needs 3"), "{}", e.msg);
        let e = parse("// @pattern x \"X\"\n// @param a \"A\" 0 1 0.5 choices=a|b\n").unwrap_err();
        assert!(e.msg.contains("whole-number"), "{}", e.msg);
        let e = parse("// @pattern x \"X\"\n// @param a \"A\" 0 1 0 choices=a||\n").unwrap_err();
        assert!(e.msg.contains("empty"), "{}", e.msg);
        let e = parse("// @pattern x \"X\"\n// @param a \"A\" 0 1 0 u v\n").unwrap_err();
        assert_eq!(e.line, 2);
    }

    #[test]
    fn plain_comments_and_code_are_ignored() {
        let d =
            parse("// just a note\n// @pattern x \"X\"\n// another @ note\nfn f() {}\n").unwrap();
        assert_eq!(d.id, "x");
        assert!(d.params.is_empty());
        assert!(d.palette.is_none());
    }
}
