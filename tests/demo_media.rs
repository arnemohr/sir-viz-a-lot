//! 007-T4.2 — every bundled demo loads clean, audits with no critical
//! findings, and reports the current schema version.
//!
//! Complements the per-demo tests in `src/project/audit.rs`
//! (`first_run_canonical_demo_audits_clean`, `film_strip_demo_audits_clean`,
//! `test_grid_demo_audits_clean`), which assert an *exact* zero-finding
//! audit for the three demos that predate this test. This test instead
//! enumerates `assets/demos/*.rmap.json` automatically — so a new demo
//! (like `led-wall`, added by this task) is covered without a matching
//! hand-written test, and the bar is "no `Critical` finding" rather than
//! "zero findings", since `led-wall`'s `Rig` fixtures may accumulate
//! `Warn`/`Info` findings as rig-aware audit checks land in later tasks.
//!
//! Also home to `resave_demos_at_current_schema`, an `#[ignore]`d
//! maintenance test: run it by hand (`cargo test --test demo_media --
//! --ignored`) after a schema bump to rewrite every bundled demo file at
//! `CURRENT_SCHEMA_VERSION` via the normal migrate-then-save path, so the
//! files on disk don't drift arbitrarily far behind the schema they're
//! guaranteed to load into.

use std::path::PathBuf;

use rmap::project::Project;
use rmap::project::audit::{AuditEnv, ProjectAudit, Severity};
use rmap::project::schema::CURRENT_SCHEMA_VERSION;

fn demos_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/demos")
}

/// Every `*.rmap.json` directly under `assets/demos/` (not its
/// subdirectories, which hold media/SVG assets, not project files).
fn demo_project_paths() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(demos_dir())
        .expect("read assets/demos")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".rmap.json"))
        })
        .collect();
    paths.sort();
    assert!(
        !paths.is_empty(),
        "expected at least one demo project under {}",
        demos_dir().display()
    );
    paths
}

#[test]
fn all_demos_load_and_audit_without_critical_findings() {
    let env = AuditEnv {
        monitor_count: 1,
        live_monitor_uuids: Vec::new(),
    };

    for path in demo_project_paths() {
        let project = Project::load(&path)
            .unwrap_or_else(|err| panic!("demo {} failed to load: {err}", path.display()));

        assert_eq!(
            project.schema_version,
            CURRENT_SCHEMA_VERSION,
            "demo {} did not migrate to the current schema version",
            path.display(),
        );

        let findings = ProjectAudit::run_with_path(&project, &env, Some(&path));
        let critical: Vec<_> = findings
            .iter()
            .filter(|f| f.severity == Severity::Critical)
            .collect();
        assert!(
            critical.is_empty(),
            "demo {} has critical audit findings: {critical:?}",
            path.display(),
        );

        // Every layer with an on-disk asset must actually resolve to a
        // real, non-empty file — this is the render-time precondition
        // for "the demo renders something, not black" (006 §B0). Uses
        // the same `Project::resolve_asset` the render init path uses,
        // exercising the 007-T4.2 path-resolution fix end to end.
        for layer in &project.layers {
            let Some(rel) = layer.kind.asset_path() else {
                continue;
            };
            let asset = project.resolve_asset(&path, rel);
            let metadata = std::fs::metadata(&asset).unwrap_or_else(|err| {
                panic!(
                    "demo {} layer {} asset {} missing on disk: {err}",
                    path.display(),
                    layer.id,
                    asset.display(),
                )
            });
            assert!(
                metadata.len() > 0,
                "demo {} layer {} asset {} is zero-byte",
                path.display(),
                layer.id,
                asset.display(),
            );
        }
    }
}

/// Maintenance test, not run by default: reload every bundled demo
/// (which migrates it to `CURRENT_SCHEMA_VERSION` in memory via
/// `Project::load`) and save it back over the original file, so the
/// on-disk JSON stays current rather than accumulating migration debt.
/// Run by hand after any schema bump that touches the demos:
/// `cargo test --test demo_media -- --ignored resave_demos_at_current_schema`.
#[test]
#[ignore = "maintenance: run by hand to rewrite demo files at the current schema"]
fn resave_demos_at_current_schema() {
    for path in demo_project_paths() {
        let project = Project::load(&path)
            .unwrap_or_else(|err| panic!("demo {} failed to load: {err}", path.display()));
        project
            .save(&path)
            .unwrap_or_else(|err| panic!("demo {} failed to save: {err}", path.display()));
        println!(
            "resaved {} at schema_version {}",
            path.display(),
            project.schema_version
        );
    }
}

/// 008-T1.10 — the spec-008 §Verification migration bullet, end to end on a
/// *real* project file rather than a hand-built minimal blob: "a v14 project
/// containing a `"CanvasSample"` fixture **and** a cue saved with it loads,
/// recalls the cue, and re-saves as v15".
///
/// The unit tests in `src/project/migrate.rs`
/// (`migrate_v14_to_v15_rewrites_string_canvas_sample`,
/// `..._walks_cue_snapshots`) pin the JSON rewrite and the `restore_scene`
/// contract on synthetic values. This one takes the shipped `led-wall` demo,
/// winds it back to the v14 wire form (Strip A's content demoted to the bare
/// string `"CanvasSample"`, a cue added whose snapshot is that same project
/// JSON), writes it to disk, and drives the whole operator path:
/// `Project::load` → typed content → cue recall → `save` → reload at v15.
/// Catches anything the synthetic fixtures leave out — an audit that rejects
/// the migrated project, a `restore_scene` that trips over the demo's real
/// layer set, a save that writes the old version number.
#[test]
fn v14_canvas_sample_project_with_a_cue_loads_recalls_and_resaves_at_v15() {
    // ── build the v14 file from the shipped demo ────────────────────────
    let source = demos_dir().join("led-wall.rmap.json");
    let text = std::fs::read_to_string(&source).expect("read led-wall demo");
    let mut value: serde_json::Value = serde_json::from_str(&text).expect("parse led-wall demo");

    value["schema_version"] = serde_json::json!(14);
    // Strip A (`id: 1`) goes back to the v14 bare-string form.
    value["rig"]["fixtures"][0]["content"] = serde_json::json!("CanvasSample");
    assert_eq!(
        value["rig"]["fixtures"][0]["name"], "Strip A — bottom",
        "fixture 0 is expected to be Strip A; the demo changed shape"
    );

    // A cue whose snapshot is the whole v14 project — the case that made the
    // migration walk `cues[*].snapshot`, since `restore_scene` never calls
    // `migrate()`.
    let snapshot = value.clone();
    value["cues"] = serde_json::json!([{ "name": "cue-1", "snapshot": snapshot }]);

    let dir = std::env::temp_dir().join(format!("rmap_008_t1_10_migration_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("v14-canvas-sample.rmap.json");
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&value).expect("serialize v14 fixture"),
    )
    .expect("write v14 fixture");

    // ── 1. it loads ─────────────────────────────────────────────────────
    let mut project = Project::load(&path).expect("v14 CanvasSample project must load");
    assert_eq!(project.schema_version, CURRENT_SCHEMA_VERSION);

    // ── 2. the fixture is the typed object form with empty params ───────
    assert_eq!(
        project.rig.fixtures[0].content,
        rmap::rig::schema::FixtureContent::CanvasSample {
            params: std::collections::HashMap::new()
        },
        "Strip A's bare-string content must migrate to CanvasSample {{ params: {{}} }}"
    );

    // ── 3. no critical audit findings (same bar as the bundled demos) ───
    let env = AuditEnv {
        monitor_count: 1,
        live_monitor_uuids: Vec::new(),
    };
    let findings = ProjectAudit::run_with_path(&project, &env, Some(&path));
    let critical: Vec<_> = findings
        .iter()
        .filter(|f| f.severity == Severity::Critical)
        .collect();
    assert!(
        critical.is_empty(),
        "migrated v14 CanvasSample project has critical audit findings: {critical:#?}"
    );

    // ── 4. the cue recalls ──────────────────────────────────────────────
    assert_eq!(project.cues.len(), 1, "the v14 cue must survive migration");
    let snapshot = project.cues[0].snapshot.clone();
    rmap::project::restore_scene(&mut project, &snapshot)
        .expect("restore_scene on the migrated cue snapshot must succeed");
    assert_eq!(
        project.rig.fixtures[0].content,
        rmap::rig::schema::FixtureContent::CanvasSample {
            params: std::collections::HashMap::new()
        },
        "the recalled cue's nested fixture content must also be the object form"
    );

    // ── 5. re-save says v15 ─────────────────────────────────────────────
    let out = dir.join("resaved.rmap.json");
    project.save(&out).expect("re-save migrated project");
    let resaved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).expect("read re-saved project"))
            .expect("parse re-saved project");
    assert_eq!(
        resaved["schema_version"],
        serde_json::json!(CURRENT_SCHEMA_VERSION),
        "re-save must write the current schema version"
    );
    assert_eq!(
        resaved["rig"]["fixtures"][0]["content"],
        serde_json::json!({ "CanvasSample": { "params": {} } }),
        "re-save must write the object form, not the v14 bare string"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 009-T1.10 — the spec-009 §Verification migration bullet on a real v15
/// file: the shipped `led-wall` demo is still v15 on disk. With a cue whose
/// snapshot is that v15 project, it loads, every fixture (and the cue's
/// nested rig) gets `transfer.gamma 1.0`, the cue recalls, the Art-Net
/// bytes for a mid-grey frame are the raw bytes they were before v16, and a
/// fixture patched fresh (`Transfer::default()`, 2.2) curves them.
#[test]
fn v15_led_wall_with_a_cue_migrates_to_identity_transfer_and_keeps_its_bytes() {
    use rmap::rig::effects::Rgb;
    use rmap::rig::mapper::build_rig_frames;
    use rmap::rig::schema::Transfer;

    let source = demos_dir().join("led-wall.rmap.json");
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&source).expect("read led-wall"))
            .expect("parse led-wall");
    assert_eq!(
        value["schema_version"],
        serde_json::json!(15),
        "demo is the v15 fixture"
    );
    assert!(
        value["rig"]["fixtures"][0]["patch"]
            .get("transfer")
            .is_none(),
        "a v15 patch has no transfer"
    );
    let snapshot = value.clone();
    value["cues"] = serde_json::json!([{ "name": "cue-1", "snapshot": snapshot }]);

    let dir = std::env::temp_dir().join(format!("rmap_009_t1_10_migration_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("v15-led-wall.rmap.json");
    std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

    let mut project = Project::load(&path).expect("v15 led-wall must load");
    assert_eq!(project.schema_version, CURRENT_SCHEMA_VERSION);
    assert!(!project.rig.fixtures.is_empty());
    for f in &project.rig.fixtures {
        assert_eq!(f.patch.transfer.gamma, 1.0, "{}: migrated gamma", f.name);
    }

    let snapshot = project.cues[0].snapshot.clone();
    rmap::project::restore_scene(&mut project, &snapshot).expect("cue recalls");
    for f in &project.rig.fixtures {
        assert_eq!(f.patch.transfer.gamma, 1.0, "{}: recalled gamma", f.name);
    }

    let grey = |rig: &rmap::rig::schema::Rig| {
        let colors: Vec<_> = rig
            .fixtures
            .iter()
            .map(|f| (f.id, vec![Rgb(128, 128, 128); f.pixel_count() as usize]))
            .collect();
        build_rig_frames(rig, &colors)
    };
    let bytes: Vec<u8> = grey(&project.rig)
        .frames
        .iter()
        .flat_map(|u| u.data)
        .collect();
    assert!(bytes.contains(&128), "patched channels carry the colour");
    assert!(
        bytes.iter().all(|b| *b == 0 || *b == 128),
        "gamma 1.0 must send the raw pre-v16 bytes"
    );

    // A freshly patched fixture defaults to the LED curve.
    assert_eq!(Transfer::default().gamma, 2.2);
    let mut fresh = project.rig.clone();
    fresh.fixtures[0].patch.transfer = Transfer::default();
    let curved: Vec<u8> = grey(&fresh).frames.iter().flat_map(|u| u.data).collect();
    assert!(curved.contains(&56), "2.2 curves 128 → 56");

    let out = dir.join("resaved.rmap.json");
    project.save(&out).expect("re-save");
    let resaved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(
        resaved["rig"]["fixtures"][0]["patch"]["transfer"],
        serde_json::json!({ "gamma": 1.0 })
    );
    let _ = std::fs::remove_dir_all(&dir);
}
