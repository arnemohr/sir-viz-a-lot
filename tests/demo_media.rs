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
