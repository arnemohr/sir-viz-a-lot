//! 009-T3.1 — runtime validation of a user pattern file (spec D8, F6).
//!
//! [`validate_pattern`] is everything a worker thread can decide without the
//! GPU, in order:
//!
//! 1. the manifest ([`manifest::parse`]);
//! 2. naga parse of `prelude \n user` and the **contract check** on its IR:
//!    a function named `pattern` with exactly one argument of type
//!    `PatternIn`, returning `vec4<f32>`; no global variables beyond the
//!    prelude's (authors never declare bindings); no entry points;
//! 3. naga parse + validate of the full `prelude \n user \n entry` module.
//!
//! Every error carries a **user-file** line (naga line − prelude lines,
//! 1-based) and column. An error that lands in the prelude or past the end
//! of the user file is a contract error (line 0): the file broke something
//! it does not own, e.g. redefined a library function.
//!
//! Passing here does not guarantee the pipeline builds — the backend may
//! still refuse (a feature the device lacks); that is caught by the error
//! scope in `PatternPipelines` (T3.3).

use std::fmt;
use std::sync::OnceLock;

use super::assemble;
use super::manifest::{self, PatternDef};

/// A validation failure, located in the user file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternError {
    /// 1-based line in the user file; `0` = whole-file / contract.
    pub line: usize,
    /// 1-based column; `0` when unknown.
    pub col: usize,
    pub msg: String,
}

impl PatternError {
    fn whole(msg: impl Into<String>) -> Self {
        Self {
            line: 0,
            col: 0,
            msg: msg.into(),
        }
    }
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.line, self.col) {
            (0, _) => write!(f, "{}", self.msg),
            (l, 0) => write!(f, "line {l}: {}", self.msg),
            (l, c) => write!(f, "line {l}:{c}: {}", self.msg),
        }
    }
}

impl std::error::Error for PatternError {}

/// A file that passed every CPU-side check.
#[derive(Debug, Clone)]
pub struct ValidatedPattern {
    pub def: PatternDef,
    /// The validated `prelude + user + entry` module (kept for callers that
    /// want reflection; wgpu gets the WGSL text, spec F7).
    pub module: naga::Module,
}

/// The signature every pattern must have, as shown in error messages.
pub const SIGNATURE: &str = "fn pattern(p: PatternIn) -> vec4<f32>";

/// Globals the prelude declares on its own (uniform, palette, sampler).
fn prelude_globals() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        naga::front::wgsl::parse_str(assemble::PRELUDE_WGSL)
            .map(|m| m.global_variables.len())
            // The prelude is build.rs-validated; unreachable in practice.
            .unwrap_or(3)
    })
}

/// Maps assembled-source positions back to the user file.
struct LineMap<'a> {
    assembled: &'a str,
    offset: usize,
    user_lines: usize,
}

impl LineMap<'_> {
    /// `Some((line, col))` when `span` falls inside the user file.
    fn user(&self, span: naga::Span) -> Option<(usize, usize)> {
        if !span.is_defined() {
            return None;
        }
        let loc = span.location(self.assembled);
        let line = (loc.line_number as usize).checked_sub(self.offset)?;
        (1..=self.user_lines.max(1))
            .contains(&line)
            .then_some((line, loc.line_position as usize))
    }

    fn error(&self, spans: impl Iterator<Item = naga::Span>, msg: String) -> PatternError {
        match spans.filter_map(|s| self.user(s)).next() {
            Some((line, col)) => PatternError { line, col, msg },
            None => PatternError::whole(format!("contract: {msg}")),
        }
    }
}

fn validator() -> naga::valid::Validator {
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    )
}

fn parse_error(map: &LineMap<'_>, e: &naga::front::wgsl::ParseError) -> PatternError {
    let label = e
        .labels()
        .find(|(span, _)| map.user(*span).is_some())
        .map(|(_, l)| l.to_string())
        .filter(|l| !l.is_empty());
    let msg = match label {
        Some(l) if l != e.message() => format!("{} ({l})", e.message()),
        _ => e.message().to_string(),
    };
    map.error(e.labels().map(|(s, _)| s), msg)
}

fn validation_error(
    map: &LineMap<'_>,
    e: &naga::WithSpan<naga::valid::ValidationError>,
) -> PatternError {
    // The inner error's own `Display` is terse; its source chain says why.
    let mut msg = e.as_inner().to_string();
    let mut src = std::error::Error::source(e.as_inner());
    while let Some(s) = src {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        src = s.source();
    }
    map.error(e.spans().map(|(s, _)| *s), msg)
}

/// Validate a user pattern file. See the module docs for the checks.
pub fn validate_pattern(source: &str) -> Result<ValidatedPattern, PatternError> {
    let def = manifest::parse(source).map_err(|e| PatternError {
        line: e.line,
        col: 0,
        msg: e.msg,
    })?;
    let offset = assemble::prelude_line_count();
    let user_lines = source.lines().count();

    // ---- contract check on prelude + user (F6) -------------------------
    let pu = assemble::assemble_prelude_user(source);
    let map = LineMap {
        assembled: &pu,
        offset,
        user_lines,
    };
    let module = naga::front::wgsl::parse_str(&pu).map_err(|e| parse_error(&map, &e))?;
    check_contract(&module, &map)?;

    // ---- the full module ------------------------------------------------
    let full = assemble::assemble_pattern(source);
    let map = LineMap {
        assembled: &full,
        offset,
        user_lines,
    };
    let module = naga::front::wgsl::parse_str(&full).map_err(|e| parse_error(&map, &e))?;
    validator()
        .validate(&module)
        .map_err(|e| validation_error(&map, &e))?;
    Ok(ValidatedPattern { def, module })
}

fn check_contract(module: &naga::Module, map: &LineMap<'_>) -> Result<(), PatternError> {
    let Some((handle, f)) = module
        .functions
        .iter()
        .find(|(_, f)| f.name.as_deref() == Some("pattern"))
    else {
        return Err(PatternError::whole(format!(
            "no `pattern` function — a pattern file must define `{SIGNATURE}`"
        )));
    };
    let span = module.functions.get_span(handle);
    let at = |msg: String| {
        let (line, col) = map.user(span).unwrap_or((0, 0));
        PatternError { line, col, msg }
    };
    let type_name = |ty: naga::Handle<naga::Type>| module.types[ty].name.clone();
    let arg_ok =
        f.arguments.len() == 1 && type_name(f.arguments[0].ty).as_deref() == Some("PatternIn");
    if !arg_ok {
        return Err(at(format!(
            "`pattern` must take exactly one `PatternIn` argument — expected `{SIGNATURE}`"
        )));
    }
    let ret_ok = f.result.as_ref().is_some_and(|r| {
        module.types[r.ty].inner
            == naga::TypeInner::Vector {
                size: naga::VectorSize::Quad,
                scalar: naga::Scalar::F32,
            }
    });
    if !ret_ok {
        return Err(at(format!(
            "`pattern` must return `vec4<f32>` — expected `{SIGNATURE}`"
        )));
    }
    if module.global_variables.len() != prelude_globals() {
        let extra = module
            .global_variables
            .iter()
            .map(|(h, _)| module.global_variables.get_span(h))
            .find(|s| map.user(*s).is_some());
        let msg = "patterns may not declare bindings or `var<…>` globals — \
                   read inputs through `rmap`, `param(i)` and `palette(t)`"
            .to_string();
        return Err(match extra.and_then(|s| map.user(s)) {
            Some((line, col)) => PatternError { line, col, msg },
            None => PatternError::whole(msg),
        });
    }
    if let Some(ep) = module.entry_points.first() {
        // Entry points carry no arena span; name it instead.
        return Err(PatternError::whole(format!(
            "entry point `{}` — patterns may not declare `@vertex` / `@fragment` / `@compute` \
             functions (rmap adds its own)",
            ep.name
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "// @pattern t \"T\"\n// @param speed \"Speed\" 0 2 1\n";

    fn err(body: &str) -> PatternError {
        validate_pattern(&format!("{HEAD}{body}")).expect_err("must fail")
    }

    #[test]
    fn every_builtin_validates() {
        for (file, src) in super::super::registry::builtin_files() {
            validate_pattern(src).unwrap_or_else(|e| panic!("{file}: {e}"));
        }
    }

    #[test]
    fn a_good_file_passes_with_its_manifest() {
        let v = validate_pattern(&format!(
            "{HEAD}fn pattern(p: PatternIn) -> vec4<f32> {{\n    return vec4<f32>(palette(p.pos.x).rgb * param(0u), 1.0);\n}}\n"
        ))
        .expect("valid");
        assert_eq!(v.def.id, "t");
        assert_eq!(v.def.params.len(), 1);
        assert!(v.module.entry_points.iter().any(|e| e.name == "fs_main"));
    }

    /// The T3.1 acceptance table: each broken source, the user-file line
    /// the error must point at, and a fragment of the message.
    #[test]
    fn broken_sources_report_exact_user_lines() {
        // HEAD is lines 1–2; bodies start on line 3.
        let cases: &[(&str, &str, usize, &str)] = &[
            (
                "syntax error (missing semicolon)",
                "fn pattern(p: PatternIn) -> vec4<f32> {\n    let a = 1.0\n    return vec4<f32>(a);\n}\n",
                5,
                "expected",
            ),
            (
                "type error (f32 + vec2)",
                "fn pattern(p: PatternIn) -> vec4<f32> {\n    let a = 1.0 + p.uv;\n    let b: f32 = a;\n    return vec4<f32>(b);\n}\n",
                5,
                "",
            ),
            (
                "unknown identifier",
                "fn pattern(p: PatternIn) -> vec4<f32> {\n    return vec4<f32>(nope);\n}\n",
                4,
                "nope",
            ),
            (
                "missing pattern",
                "fn not_pattern(p: PatternIn) -> vec4<f32> {\n    return vec4<f32>(1.0);\n}\n",
                0,
                "no `pattern` function",
            ),
            (
                "wrong argument",
                "\nfn pattern(uv: vec2<f32>) -> vec4<f32> {\n    return vec4<f32>(uv, 0.0, 1.0);\n}\n",
                4,
                "exactly one `PatternIn`",
            ),
            (
                "wrong return type",
                "fn pattern(p: PatternIn) -> vec3<f32> {\n    return vec3<f32>(1.0);\n}\n",
                3,
                "must return `vec4<f32>`",
            ),
            (
                "extra binding",
                "@group(1) @binding(0) var<uniform> mine: vec4<f32>;\nfn pattern(p: PatternIn) -> vec4<f32> {\n    return mine;\n}\n",
                3,
                "may not declare bindings",
            ),
            (
                "own entry point",
                "fn pattern(p: PatternIn) -> vec4<f32> {\n    return vec4<f32>(1.0);\n}\n@fragment\nfn mine() -> @location(0) vec4<f32> {\n    return vec4<f32>(1.0);\n}\n",
                0,
                "entry point",
            ),
            (
                "redefines a library function",
                "fn palette(t: f32) -> vec4<f32> {\n    return vec4<f32>(t);\n}\nfn pattern(p: PatternIn) -> vec4<f32> {\n    return palette(0.5);\n}\n",
                3,
                "redefinition",
            ),
        ];
        for (name, body, line, frag) in cases {
            let e = err(body);
            assert_eq!(e.line, *line, "{name}: {e}");
            assert!(
                e.msg.to_lowercase().contains(&frag.to_lowercase()),
                "{name}: message {:?} lacks {frag:?}",
                e.msg
            );
        }
    }

    #[test]
    fn bad_manifest_reports_its_line() {
        let e = validate_pattern(
            "// @pattern t \"T\"\n// @param a \"A\" 1 0 0.5\nfn pattern(p: PatternIn) -> vec4<f32> { return vec4<f32>(1.0); }\n",
        )
        .expect_err("min > max");
        assert_eq!((e.line, e.col), (2, 0), "{e}");
        let e =
            validate_pattern("fn pattern(p: PatternIn) -> vec4<f32> { return vec4<f32>(1.0); }\n")
                .expect_err("no @pattern");
        assert_eq!(e.line, 0, "{e}");
    }

    #[test]
    fn columns_are_reported() {
        let e = err("fn pattern(p: PatternIn) -> vec4<f32> {\n    return vec4<f32>(nope);\n}\n");
        assert_eq!(e.line, 4);
        assert!(e.col > 1, "column of `nope`: {e}");
        assert!(e.to_string().starts_with("line 4:"), "{e}");
    }

    #[test]
    fn never_panics_on_garbage() {
        for src in [
            "",
            "\u{0}\u{1}",
            "// @pattern x \"X\"\n}}}}",
            "// @pattern x \"X\"\nfn pattern(p: PatternIn) -> vec4<f32> { loop {} }",
            "// @pattern x \"X\"\n/* unterminated",
        ] {
            let _ = validate_pattern(src);
        }
    }
}
