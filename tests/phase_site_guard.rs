//! 011-T0.8 — phase-site guard.
//!
//! After the first tempo change the show clock's stored beat count
//! (`Clock::beats`) and `seconds × bpm / 60` disagree by `t × Δbpm / 60`
//! beats, so any production code that derives musical *phase* from seconds
//! and BPM silently drifts off the grid (`specs/011-pro-dj-link.md` §6.2).
//! Goldens at constant tempo cannot see that; this scan can.
//!
//! Heuristic: a non-comment line outside `#[cfg(test)]` that mentions a
//! time value (`t_secs`, `elapsed`, `.time`, `time *`, `musical`) together
//! with BPM arithmetic (`/ 60`, `60 /`, `* bpm`, `bpm *`). The allow-list
//! names the few sanctioned sites; adding to it needs a reason.

use std::path::Path;

/// `(file suffix, line substring, reason)`.
const ALLOW: &[(&str, &str, &str)] = &[
    (
        "src/clock.rs",
        "self.musical_advance(t) * self.bpm as f64 / 60.0",
        "the accumulator itself",
    ),
    (
        "src/rig/effects/shared/phase.rs",
        "(input.t_secs * input.bpm.max(1.0) / 60.0) as f64",
        "NaN fallback for tests / stills",
    ),
    (
        "src/rig/effects/shared/phase.rs",
        "input.prev_t_secs * input.bpm.max(1.0) / 60.0",
        "NaN fallback for tests / stills",
    ),
    (
        "src/render/patterns/gpu.rs",
        "let beats = (time * bpm.max(1.0) / 60.0) as f64;",
        "PatternFrame::new, constant-tempo constructor for tests",
    ),
    (
        "src/ui/inspector/content.rs",
        "let beats = t_secs * bpm / 60.0;",
        "still preview on egui UI time, not the show clock",
    ),
];

fn is_violation(line: &str) -> bool {
    let code = line.trim_start();
    if code.starts_with("//") {
        return false;
    }
    let has_time = ["t_secs", "elapsed", ".time", "time *", "musical"]
        .iter()
        .any(|k| code.contains(k));
    let has_bpm_math = code.contains("bpm")
        && ["/ 60", "/60", "60.0 /", "60 /", "* bpm", "*bpm", "bpm *"]
            .iter()
            .any(|k| code.contains(k));
    has_time && has_bpm_math
}

fn scan(file: &str, text: &str, found: &mut Vec<String>) {
    for (i, line) in text.lines().enumerate() {
        if line.starts_with("#[cfg(test)]") {
            // Test modules sit at the end of each file by convention.
            break;
        }
        if !is_violation(line) {
            continue;
        }
        let allowed = ALLOW
            .iter()
            .any(|(f, snippet, _)| file.ends_with(f) && line.contains(snippet));
        if !allowed {
            found.push(format!("{file}:{}: {}", i + 1, line.trim()));
        }
    }
}

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_seconds_times_bpm_phase_outside_the_clock() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    walk(&root.join("src"), &mut files);
    let mut found = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).expect("read source");
        let rel = f
            .strip_prefix(root)
            .unwrap_or(f)
            .to_string_lossy()
            .replace('\\', "/");
        scan(&rel, &text, &mut found);
    }
    assert!(
        found.is_empty(),
        "phase derived from seconds × BPM outside the clock — read `Clock::beats` / \
         `EffectInput::beats` / `shared::phase::beats` instead (spec 011 §6.2):\n{}",
        found.join("\n")
    );
}

#[test]
fn guard_catches_a_planted_derivation() {
    let mut found = Vec::new();
    scan(
        "src/rig/effects/planted.rs",
        "fn f() {\n    let beats = input.t_secs * bpm / 60.0;\n}\n",
        &mut found,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    // …but not in a comment, nor inside the test module.
    let mut found = Vec::new();
    scan(
        "src/x.rs",
        "// let b = t_secs * bpm / 60.0;\n#[cfg(test)]\nlet b = t_secs * bpm / 60.0;\n",
        &mut found,
    );
    assert!(found.is_empty(), "{found:?}");
}
