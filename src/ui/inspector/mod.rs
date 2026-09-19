//! 007-T0.5 — the docked inspector and the [`InspectorSection`] registry.
//!
//! **One selection, one inspector** (006 §C2). The inspector is a permanent
//! right-hand panel that describes whatever [`Selection`] holds — a layer, an
//! effect node, a cue, an output, a fixture — or the *show* when nothing is
//! selected. It is collapsible to a rail and never closable.
//!
//! The panel itself knows nothing about layers, masks or fixtures. It renders
//! a header (selection identity) and then every registered section whose
//! [`InspectorSection::applies`] says yes, each in a
//! [`crate::ui::primitives::section_card`]. Adding a section is one new file
//! plus one line in [`registry`].
//!
//! ## Section order is the registry order
//!
//! Sections render in the order [`registry`] lists them, so the list is a
//! layout decision, not an implementation detail: Source before Look before
//! Geometry before Mask before Bindings, because that is the order an operator
//! answers questions about a surface.

pub mod legacy;
pub mod registry;

use crate::project::command::Mutation;
use crate::project::schema::Project;
use crate::ui::primitives;
use crate::ui::{Selection, UiAction, UiState};
use crate::windows::control_panel::{ControlPanelInputs, ControlPanelState};
use crate::windows::scene_editor::SceneEditorState;
use crate::windows::theme;
use crate::windows::toast::Toast;

/// Everything a section is allowed to touch, and nothing else.
///
/// # Borrowing rules
///
/// Every field is a disjoint borrow held for the duration of one frame, so a
/// section may use several at once. Three consequences worth internalising:
///
/// 1. **Never mutate `project` directly.** Push a [`Mutation`] with
///    [`SectionCx::push_mutation`]; `app.rs` drains the queue through
///    `UndoStack` after the frame. A direct field write is a silent
///    undo-stack hole (`src/project/CLAUDE.md`).
/// 2. **Never keep a copy of the selection.** Read [`SectionCx::selection`]
///    (a `Copy` snapshot) and write through [`SectionCx::select`], which also
///    applies [`Selection::implies_mode`]. A section with its own
///    `selected_row: usize` will desync from the browser within one frame.
/// 3. **Never reach for the GPU / windows / threads.** Emit a [`UiAction`]
///    with [`SectionCx::act`] and let `app.rs` do it outside the borrow chain.
///
/// `panel` and `scene` are **transitional**: they expose the pre-007
/// `ControlPanelState` caches (preset browser, thumbnail cache, pending
/// queues) and the scene-editor session state (edit mode, drag, selection
/// storage). The legacy placeholder sections need them; new sections written
/// in Wave 1+ should not.
pub struct SectionCx<'a> {
    /// The show. Read freely; change only via [`SectionCx::push_mutation`].
    pub project: &'a mut Project,
    /// Session-only workspace arrangement.
    pub ui_state: &'a mut UiState,
    /// What the operator is working on, this frame.
    pub selection: Selection,
    /// Per-frame inputs from `app.rs` (textures, telemetry, monitor names,
    /// output size, undo availability, …).
    pub inputs: &'a ControlPanelInputs,
    /// Session-scoped requests back to `app.rs`.
    pub actions: &'a mut Vec<UiAction>,
    /// Transitional — pre-007 panel caches + the pending-work queues that
    /// [`SectionCx::push_mutation`] / [`SectionCx::toast`] write into.
    pub panel: &'a mut ControlPanelState,
    /// Transitional — scene-editor session state; the current home of the
    /// selection and the edit mode.
    pub scene: &'a mut SceneEditorState,
}

impl SectionCx<'_> {
    /// Queue a reversible project change. Drained into `UndoStack` after the
    /// frame, so `⌘Z` takes it back.
    pub fn push_mutation(&mut self, m: Mutation) {
        self.panel.pending_mutations.push(m);
    }

    /// Queue an operator-facing toast.
    #[allow(dead_code)] // first users land with the real sections in T1.3 / T1.7
    pub fn toast(&mut self, t: Toast) {
        self.panel.pending_toasts.push(t);
    }

    /// Queue a session-scoped request for `app.rs`.
    #[allow(dead_code)] // first users land with the perform bar (T1.5) and add flows (T1.7)
    pub fn act(&mut self, a: UiAction) {
        self.actions.push(a);
    }

    /// Change the selection, honouring spec §3.3: a selection that implies a
    /// mode (mask vertex → Mask, fixture → Rig) switches the stage with it.
    /// Always go through here — never write `scene.selected` from a section.
    pub fn select(&mut self, sel: Selection) {
        if let Some(mode) = sel.implies_mode() {
            if self.scene.mode != mode {
                self.scene.previous_mode = Some(self.scene.mode);
                self.scene.mode = mode;
            }
        }
        self.scene.selected = sel;
        self.selection = sel;
    }

    /// The selected layer, if the selection names one.
    #[allow(dead_code)] // used by the real per-layer sections (T1.3)
    pub fn selected_layer(&self) -> Option<usize> {
        self.selection
            .layer_index()
            .filter(|i| *i < self.project.layers.len())
    }
}

/// One collapsible block of the inspector, filtered by [`Selection`].
///
/// Implementors are constructed fresh each frame by [`registry`]; keep any
/// persistent per-widget state in egui memory (keyed off [`Self::id`]) rather
/// than in `self`, so the section stays cheap to build and impossible to
/// desync from the project.
pub trait InspectorSection {
    /// Stable identifier. Used as the egui id-salt for the section's
    /// open/closed state, so it must not change when [`Self::title`] does.
    fn id(&self) -> &'static str;

    /// Operator-facing heading.
    fn title(&self) -> &str;

    /// Whether this section has anything to say about `sel`. Sections are
    /// filtered, never disabled — an inspector full of greyed-out cards is
    /// how the v3 panel got four disclosure levels deep (006 §B4).
    fn applies(&self, sel: &Selection, p: &Project) -> bool;

    /// Whether the card starts expanded. Default `true`: the operator should
    /// see their controls without a click (spec §11.1).
    fn default_open(&self) -> bool {
        true
    }

    /// Render the card body.
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut SectionCx);
}

/// The registered inspector sections, in render order.
pub fn registry() -> Vec<Box<dyn InspectorSection>> {
    registry::sections()
}

/// Render the whole inspector body: identity header, then every applicable
/// section as a card. Call inside the right `SidePanel`.
pub fn show_inspector(ui: &mut egui::Ui, cx: &mut SectionCx) {
    show_header(ui, cx);
    ui.add_space(theme::SP_2);

    egui::ScrollArea::vertical()
        .id_salt("rmap_inspector_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut sections = registry();
            let mut shown = 0usize;
            for section in sections.iter_mut() {
                if !section.applies(&cx.selection, cx.project) {
                    continue;
                }
                shown += 1;
                // `id`/`title`/`default_open` are read *before* the closure so
                // the closure's unique borrow of `section` doesn't overlap them.
                let (id, title, open) = (
                    section.id(),
                    section.title().to_string(),
                    section.default_open(),
                );
                primitives::section_card(ui, id, &title, open, |ui| section.show(ui, cx));
            }
            // Breathing room so the last card never sits flush on the panel edge.
            ui.add_space(theme::SP_4);
            if shown == 0 {
                ui.add_space(theme::SP_2);
                ui.label(
                    egui::RichText::new("Nothing to edit for this selection yet.")
                        .color(theme::TEXT_TERTIARY),
                );
            }
        });
}

/// Selection identity: glyph · name · kind · chips (spec §3.2).
///
/// This is the answer to "what is selected?" — question 2 of the four the
/// workspace has to answer at a glance (006 §B intro).
fn show_header(ui: &mut egui::Ui, cx: &mut SectionCx) {
    let sel = cx.selection;
    let name = selection_name(cx.project, sel, &cx.inputs.project_name);

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(
            egui::RichText::new(primitives::selection_glyph(sel))
                .size(15.0)
                .color(theme::ACCENT),
        );
        ui.label(
            egui::RichText::new(name)
                .strong()
                .color(theme::TEXT_PRIMARY),
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::SP_1;
        primitives::chip(ui, sel.kind_label(), theme::TEXT_SECONDARY);
        for (text, color) in selection_chips(cx.project, sel) {
            primitives::chip(ui, &text, color);
        }
    });
    ui.separator();
}

/// Human-readable name for the current selection.
fn selection_name(project: &Project, sel: Selection, project_name: &str) -> String {
    match sel {
        Selection::None => project_name.to_string(),
        Selection::Cue(i) => project
            .cues
            .get(i)
            .map(|c| format!("{}. {}", i + 1, c.name))
            .unwrap_or_else(|| format!("Cue {}", i + 1)),
        Selection::Output(i) => format!("Output {i}"),
        Selection::Fixture(id) => project
            .rig
            .fixtures
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.name.clone())
            .unwrap_or_else(|| format!("Fixture {}", id.0)),
        Selection::Universe(u) => project
            .rig
            .universes
            .iter()
            .find(|x| x.id == u)
            .filter(|x| !x.label.is_empty())
            .map(|x| x.label.clone())
            .unwrap_or_else(|| format!("Universe {u}")),
        other => other
            .layer_index()
            .and_then(|i| project.layers.get(i))
            .map(|l| l.display_name().to_string())
            .unwrap_or_else(|| "—".to_string()),
    }
}

/// Metadata chips for the header — `Mask · 5`, `U1 ch 301`, `1920×1080`.
fn selection_chips(project: &Project, sel: Selection) -> Vec<(String, egui::Color32)> {
    let mut chips = Vec::new();
    match sel {
        Selection::WarpCorner { corner: (r, c), .. } => {
            chips.push((format!("corner {r},{c}"), theme::MESH));
        }
        Selection::BezierHandle { anchor: (r, c), .. } => {
            chips.push((format!("anchor {r},{c}"), theme::MESH));
        }
        Selection::MaskVertex { vertex, .. } => {
            chips.push((format!("vertex {vertex}"), theme::MASK));
        }
        Selection::EffectNode { node, .. } => {
            chips.push((format!("node {node}"), theme::ACCENT_DIM));
        }
        Selection::Output(i) => {
            if let Some(t) = project.output_targets.get(i) {
                chips.push((
                    format!("display {}", t.fallback_index),
                    theme::TEXT_SECONDARY,
                ));
            }
        }
        _ => {}
    }
    if let Some(layer) = sel.layer_index().and_then(|i| project.layers.get(i)) {
        let masks = layer.warp.mask_polygon.len();
        if masks > 0 {
            chips.push((format!("Mask · {masks}"), theme::MASK));
        }
        if !layer.effects.is_empty() {
            chips.push((format!("Look · {}", layer.effects.len()), theme::ACCENT_DIM));
        }
        if layer.muted {
            chips.push(("muted".to_string(), theme::TEXT_TERTIARY));
        }
    }
    chips
}
