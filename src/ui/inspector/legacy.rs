//! 007-T0.5 — placeholder inspector sections that wrap the pre-007 surfaces.
//!
//! These exist so the T0.5 shell can land without losing a single control.
//! Each one is a thin `impl InspectorSection` over a body that already worked;
//! Wave 1 deletes them one at a time as the real sections arrive:
//!
//! | placeholder | wraps | replaced by |
//! |---|---|---|
//! | [`LegacySelectionDetails`] | `windows::inspector` warp-corner / mask-vertex read-outs | `geometry.rs` + `mask.rs` (T1.3) |
//! | [`LegacyLayerControls`] | `controls::show_selected_layer_body` | `source/look/geometry/mask/bindings` (T1.3) |
//! | [`LegacyOutput`] | `windows::output_panel::show` | `output.rs` (T1.3) |
//! | [`LegacyShow`] | Master · Display output · Project · OSC · Diagnostics | `show.rs` (T1.3) |
//!
//! **Do not add to this file.** A new section goes in its own file and one
//! line in `registry.rs`; that is the whole point of the registry.

use super::{InspectorSection, SectionCx};
use crate::project::schema::Project;
use crate::ui::Selection;
use crate::windows::theme;

// ---------------------------------------------------------------------------
// Sub-object read-outs (warp corner / mask vertex)
// ---------------------------------------------------------------------------

/// Wraps the old floating "Selection details" window — the warp-corner
/// coordinate read-out with **Reset this corner**, and the mask-vertex
/// read-out. That window floated over the canvas on every vertex click; here
/// the same content simply appears at the top of the inspector.
pub struct LegacySelectionDetails;

impl InspectorSection for LegacySelectionDetails {
    fn id(&self) -> &'static str {
        "legacy_selection_details"
    }
    fn title(&self) -> &str {
        "Selection"
    }
    fn applies(&self, sel: &Selection, _p: &Project) -> bool {
        matches!(
            sel,
            Selection::WarpCorner { .. } | Selection::MaskVertex { .. }
        )
    }
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut SectionCx) {
        crate::windows::inspector::show(ui, cx.project, cx.panel, cx.selection);
    }
}

// ---------------------------------------------------------------------------
// Per-layer controls
// ---------------------------------------------------------------------------

/// Wraps `controls::show_selected_layer_body` — FX params, Transform, Blend
/// mode, Look chain, Source fit, Video, Effect chain, Advanced (Placement /
/// Mapping). Applies to any selection that names a layer, so editing a warp
/// corner still shows the layer it belongs to underneath.
pub struct LegacyLayerControls;

impl InspectorSection for LegacyLayerControls {
    fn id(&self) -> &'static str {
        "legacy_layer"
    }
    fn title(&self) -> &str {
        "Layer"
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        sel.layer_index().is_some_and(|i| i < p.layers.len())
    }
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut SectionCx) {
        let Some(idx) = cx.selection.layer_index() else {
            return;
        };
        crate::windows::controls::show_selected_layer_body(
            ui,
            cx.project,
            cx.panel,
            cx.ui_state,
            idx,
        );
    }
}

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

/// Wraps `windows::output_panel::show` — per-projector trims, RGB matrix,
/// edge blend, Art-Net destination, fixture groups. Pre-007 this was a right
/// `SidePanel` behind a toolbar toggle that opened *behind* the floating
/// Controls window (006 §B0); now it is what the inspector shows when an
/// output is selected.
pub struct LegacyOutput;

impl InspectorSection for LegacyOutput {
    fn id(&self) -> &'static str {
        "legacy_output"
    }
    fn title(&self) -> &str {
        "Output"
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        matches!(sel, Selection::Output(i) if *i < p.output_targets.len())
    }
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut SectionCx) {
        let monitor_names = cx.inputs.monitor_names.clone();
        let act = crate::windows::output_panel::show(ui, cx.project, cx.panel, &monitor_names);
        if !matches!(act, crate::ui::UiAction::None) {
            cx.actions.push(act);
        }
    }
}

// ---------------------------------------------------------------------------
// Show state (nothing selected)
// ---------------------------------------------------------------------------

/// The **Show** state of spec §4: what the inspector says when nothing is
/// selected — master trims, display output, project file, OSC bindings,
/// diagnostics. Pre-007 these sat *above* the per-layer controls in the
/// Controls window, so the operator scrolled past global settings to reach
/// the thing they had just clicked (006 §B4).
pub struct LegacyShow;

impl InspectorSection for LegacyShow {
    fn id(&self) -> &'static str {
        "legacy_show"
    }
    fn title(&self) -> &str {
        "Show"
    }
    fn applies(&self, sel: &Selection, _p: &Project) -> bool {
        sel.is_none()
    }
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut SectionCx) {
        use crate::windows::controls;

        sub(ui, "legacy_show_master", "Master", true, |ui| {
            controls::show_master_section(ui, cx.project, cx.panel);
        });
        sub(ui, "legacy_show_display", "Display output", false, |ui| {
            controls::show_display_output_section(ui, cx.project, cx.panel);
        });
        sub(ui, "legacy_show_project", "Project", false, |ui| {
            let monitor_names = cx.inputs.monitor_names.clone();
            controls::show_project_section(ui, cx.project, cx.panel, &monitor_names);
        });
        sub(ui, "legacy_show_osc", "OSC bindings", false, |ui| {
            controls::show_osc_bindings_summary(ui, cx.project);
        });
        sub(ui, "legacy_show_diag", "Diagnostics", false, |ui| {
            controls::show_diagnostics_section(
                ui,
                cx.inputs.texture_upload_dropped,
                #[cfg(feature = "lighting")]
                cx.inputs.dmx_active,
                #[cfg(feature = "lighting")]
                cx.inputs.dmx_packet_rate,
            );
        });
    }
}

/// Nested disclosure inside a placeholder section. Deliberately *not* a
/// `primitives::section_card` — cards inside cards is the "disclosure as
/// layout" anti-pattern 006 §B4 flagged, and these all disappear in T1.3.
fn sub(
    ui: &mut egui::Ui,
    id: &str,
    title: &str,
    default_open: bool,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::CollapsingHeader::new(egui::RichText::new(title).color(theme::TEXT_SECONDARY))
        .id_salt(id)
        .default_open(default_open)
        .show(ui, add);
}
