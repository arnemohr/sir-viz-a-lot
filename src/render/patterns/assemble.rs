// 009-T2.1 (spec F8) — the one place that decides how a pattern file becomes
// a shader module. Dependency-free on purpose: `build.rs` `include!`s this
// file to validate the built-ins, and `render::patterns` includes it as a
// module for the runtime, so build-time and run-time assembly cannot drift.
//
// Plain `//` comments only: `include!` into `build.rs` rejects inner doc
// comments.

/// The prelude (uniform, bindings, `PatternIn`, shared library).
pub const PRELUDE_WGSL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/render/shaders/patterns/prelude.wgsl"
));

/// The fixed entry points (`vs_main`, `fs_main` → `pattern()`).
pub const ENTRY_WGSL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/render/shaders/patterns/entry.wgsl"
));

/// File names inside `src/render/shaders/patterns/` that are not patterns.
pub const NON_PATTERN_FILES: &[&str] = &["prelude.wgsl", "entry.wgsl"];

/// `PatternUniform` member offsets (bytes) — checked by `build.rs` against
/// naga's layout of the prelude struct and by a Rust `offset_of!` test
/// against the `#[repr(C)]` mirror, so WGSL and Rust agree by construction.
pub const PATTERN_UNIFORM_LAYOUT: &[(&str, u32)] = &[
    ("time", 0),
    ("bpm", 4),
    ("beat_phase", 8),
    ("bar_phase", 12),
    ("resolution", 16),
    ("aspect", 24),
    ("bar_index", 28),
    ("audio", 32),
    ("seed", 48),
    ("flags", 52),
    ("_pad0", 56),
    ("_pad1", 60),
    ("params", 64),
];

/// Total `PatternUniform` size in bytes.
pub const PATTERN_UNIFORM_SIZE: u32 = 128;

/// Lines the prelude occupies in the assembled source, i.e. the offset to
/// subtract from a naga line number (1-based) to get the user file's line.
pub fn prelude_line_count() -> usize {
    PRELUDE_WGSL.lines().count()
}

/// `prelude \n user` — what the contract check (spec F6) parses before the
/// entry points are appended. Same line offset as [`assemble_pattern`].
pub fn assemble_prelude_user(user: &str) -> String {
    let mut s = String::with_capacity(PRELUDE_WGSL.len() + user.len() + ENTRY_WGSL.len() + 2);
    s.push_str(PRELUDE_WGSL);
    if !PRELUDE_WGSL.ends_with('\n') {
        s.push('\n');
    }
    s.push_str(user);
    if !user.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// `prelude \n user \n entry` — the assembled module source.
pub fn assemble_pattern(user: &str) -> String {
    let mut s = assemble_prelude_user(user);
    s.push_str(ENTRY_WGSL);
    s
}
