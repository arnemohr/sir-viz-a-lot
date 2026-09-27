//! 007-T1.2 — the browser's **Layers** section.
//!
//! Replaces `windows/layer_strip.rs` (006 §B2): colour-block thumbnails keyed
//! off a hash of the internal `id`, the `id` itself shown as the label, arrow
//! reorder (two clicks per step) and no kind indicator. This section instead
//! shows a kind glyph (`primitives::kind_glyph`), the operator-facing
//! [`LayerConfig::display_name`], and drag-to-reorder — the row is a
//! `BrowserSection`, so it shares `SectionCx` with the rest of the workspace
//! and a click here updates the one [`Selection`] everyone reads.
//!
//! Deliberately dropped from the old strip: the per-layer video scrub bar and
//! the zone-role badge. Both are inspector concerns (`Source`, `Mask`) now
//! that the inspector is a permanent panel (T1.3) — a browser row's job is
//! identify + select + reorder, not host every control.

use egui::{Rect, Sense, Ui, Vec2};

use crate::project::command::{Mutation, SetLayerName};
use crate::project::schema::{self, LayerConfig, LayerOutputs};
use crate::ui::browser::{BrowserSection, empty_state};
use crate::ui::primitives::kind_glyph;
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;

/// Row height — spec §8's 26 px control row.
const ROW_H: f32 = theme::ROW_H;
/// Width/height of the kind-tinted glyph block that stands in for a live
/// thumbnail until one is cheaply available (see `thumb_block` below).
const THUMB_W: f32 = 40.0;
const THUMB_H: f32 = 22.0;
/// Each hover-revealed state icon (eye / S / M) is a square this wide, with
/// `ICON_GAP` between them. Reserved unconditionally so the name column
/// doesn't reflow width when an icon appears/disappears on hover.
const ICON_W: f32 = 18.0;
const ICON_GAP: f32 = 2.0;
const ICON_ZONE_W: f32 = ICON_W * 3.0 + ICON_GAP * 2.0;

pub struct LayersSection;

impl BrowserSection for LayersSection {
    fn id(&self) -> &'static str {
        "layers"
    }
    fn title(&self) -> &str {
        "Layers"
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let n = cx.project.layers.len();
        if n == 0 {
            empty_state(ui, "Drop a photo or SVG here, or + Add layer");
            add_layer_menu(ui, cx);
            return;
        }

        ui.spacing_mut().item_spacing.y = 0.0;

        drop_zone(ui, cx, 0);
        for idx in 0..n {
            layer_row(ui, cx, idx);
            drop_zone(ui, cx, idx + 1);
        }

        ui.add_space(theme::SP_1);
        add_layer_menu(ui, cx);
    }
}

// ── row ──────────────────────────────────────────────────────────────────

fn layer_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    // Snapshot everything the row needs to draw *before* touching `cx`
    // mutably (SectionCx borrowing rule #1/#2 — `push_mutation`/`select`
    // need `&mut cx`, so no field of `cx.project` may still be borrowed
    // when we call them).
    let (kind_str, enabled, muted, display_name, name, outputs) = {
        let layer: &LayerConfig = &cx.project.layers[idx];
        (
            kind_glyph(&layer.kind),
            layer.enabled,
            layer.muted,
            layer.display_name().to_string(),
            layer.name.clone(),
            layer.outputs,
        )
    };
    // 009-T4.3 — a layer on neither output reaches nothing, so it reads
    // like a muted one (dimmed); the M icon still shows the real flag.
    let dimmed = muted || outputs.none();
    let is_selected = matches!(cx.selection, Selection::Layer(i) if i == idx);
    let is_solo = cx.project.solo == Some(idx);

    let row_id = ui.id().with(("browser_layer_row", idx));
    let (rect, row_resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), ROW_H),
        Sense::click_and_drag(),
    );
    let hovered = row_resp.hovered();

    let painter = ui.painter_at(rect);

    // ── background + selection accent bar ───────────────────────────────
    if is_selected {
        painter.rect_filled(rect, 0.0, theme::BG_RAISED);
        let bar = Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height()));
        painter.rect_filled(bar, 0.0, theme::ACCENT);
    } else if hovered {
        painter.rect_filled(rect, 0.0, theme::BG_RAISED.linear_multiply(0.5));
    }

    // ── kind glyph block ─────────────────────────────────────────────────
    // T4.3: live thumbs — swap this neutral, kind-tinted block for a real
    // per-layer render-target readback once one is cheap to obtain (today
    // that needs GPU work `SectionCx` deliberately can't reach — rule #3).
    // No per-kind hue here on purpose: 006 §B2's complaint was thumbnails
    // that identified layers by a colour hash. The glyph alone answers
    // "what is this" (Image/Video/SVG/FX/NDI); the block is just a frame.
    let thumb_rect = Rect::from_min_size(
        egui::pos2(rect.left() + 4.0, rect.center().y - THUMB_H * 0.5),
        Vec2::new(THUMB_W, THUMB_H),
    );
    let thumb_dim = if dimmed { 0.4 } else { 1.0 };
    painter.rect_filled(
        thumb_rect,
        egui::CornerRadius::same(2),
        theme::BG_PANEL.linear_multiply(1.6 * thumb_dim),
    );
    painter.text(
        thumb_rect.center(),
        egui::Align2::CENTER_CENTER,
        kind_str,
        egui::FontId::proportional(13.0),
        theme::TEXT_SECONDARY.linear_multiply(thumb_dim),
    );
    // 009-T4.3 — output badge in the thumb block's lower-right corner
    // (neutral: state, not affordance). Both-on layers show nothing.
    if let Some(badge) = output_badge(outputs) {
        painter.text(
            thumb_rect.right_bottom() + Vec2::new(-2.0, 0.0),
            egui::Align2::RIGHT_BOTTOM,
            badge,
            egui::FontId::proportional(8.0),
            theme::TEXT_PRIMARY.linear_multiply(thumb_dim.max(0.7)),
        );
    }

    // ── icon zone (right-aligned, fixed width) ──────────────────────────
    let icons_right = rect.right() - 6.0;
    let icons_left = icons_right - ICON_ZONE_W;
    let mute_rect = Rect::from_min_size(
        egui::pos2(icons_right - ICON_W, rect.center().y - ICON_W * 0.5),
        Vec2::splat(ICON_W),
    );
    let solo_rect = mute_rect.translate(Vec2::new(-(ICON_W + ICON_GAP), 0.0));
    let eye_rect = solo_rect.translate(Vec2::new(-(ICON_W + ICON_GAP), 0.0));

    let show_eye = !enabled || hovered;
    let show_solo = is_solo || hovered;
    let show_mute = muted || hovered;

    let mut eye_clicked = false;
    let mut solo_clicked = false;
    let mut mute_clicked = false;

    if show_eye {
        let glyph = if enabled { "\u{1F441}" } else { "\u{25CB}" }; // 👁 / ○
        painter.text(
            eye_rect.center(),
            egui::Align2::CENTER_CENTER,
            glyph,
            egui::FontId::proportional(12.0),
            theme::TEXT_SECONDARY,
        );
        let resp = ui.interact(eye_rect, row_id.with("eye"), Sense::click());
        eye_clicked = resp.clicked();
    }
    if show_solo {
        let color = if is_solo {
            theme::ACCENT
        } else {
            theme::TEXT_TERTIARY
        };
        painter.text(
            solo_rect.center(),
            egui::Align2::CENTER_CENTER,
            "S",
            egui::FontId::proportional(11.0),
            color,
        );
        let resp = ui.interact(solo_rect, row_id.with("solo"), Sense::click());
        solo_clicked = resp.clicked();
    }
    if show_mute {
        let color = if muted {
            theme::ACCENT
        } else {
            theme::TEXT_TERTIARY
        };
        painter.text(
            mute_rect.center(),
            egui::Align2::CENTER_CENTER,
            "M",
            egui::FontId::proportional(11.0),
            color,
        );
        let resp = ui.interact(mute_rect, row_id.with("mute"), Sense::click());
        mute_clicked = resp.clicked();
    }

    // ── name / inline rename ─────────────────────────────────────────────
    // 007-T4.5g — the icon zone is 58 pt and the thumb block 40 pt, which
    // at the 200 pt minimum browser width left the *name* about 50 pt: a
    // row that spends most of its width on a placeholder and three icons
    // that aren't drawn. The icons are hover-revealed (spec §3.2), so the
    // space they need is reserved only while one is actually painted —
    // the name gets the full row the rest of the time, which is the state
    // the operator reads the browser in.
    let icon_zone_shown = show_eye || show_solo || show_mute;
    let name_left = thumb_rect.right() + 8.0;
    let name_right = if icon_zone_shown {
        icons_left - 8.0
    } else {
        icons_right
    };
    let name_rect = Rect::from_min_max(
        egui::pos2(name_left, rect.top()),
        egui::pos2(name_right.max(name_left), rect.bottom()),
    );

    let renaming_key = ui.id().with("browser_layers_renaming");
    let focused_key = ui.id().with("browser_layers_rename_focused");
    let renaming: Option<usize> = ui.memory(|m| m.data.get_temp(renaming_key)).unwrap_or(None);

    if renaming == Some(idx) {
        let buf_key = ui.id().with(("browser_layers_rename_buf", idx));
        let mut buf: String = ui
            .memory(|m| m.data.get_temp(buf_key))
            .unwrap_or_else(|| display_name.clone());
        let edit_id = ui.id().with(("browser_layers_rename_edit", idx));
        let already_focused: bool = ui.memory(|m| m.data.get_temp(focused_key)).unwrap_or(false);

        let edit_resp = ui.put(
            name_rect,
            egui::TextEdit::singleline(&mut buf)
                .id(edit_id)
                .desired_width(name_rect.width()),
        );
        if !already_focused {
            edit_resp.request_focus();
            ui.memory_mut(|m| m.data.insert_temp(focused_key, true));
        }
        ui.memory_mut(|m| m.data.insert_temp(buf_key, buf.clone()));

        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if escape {
            ui.memory_mut(|m| {
                m.data.remove::<Option<usize>>(renaming_key);
                m.data.remove::<bool>(focused_key);
            });
        } else if edit_resp.lost_focus() {
            if let Some(mutation) = rename_mutation(idx, &name, &buf) {
                cx.push_mutation(mutation);
            }
            ui.memory_mut(|m| {
                m.data.remove::<Option<usize>>(renaming_key);
                m.data.remove::<bool>(focused_key);
            });
        }
    } else {
        // No separate `ui.interact` over `name_rect` here — a second
        // interact on top of `row_resp` shadows it for anything under that
        // rect (egui resolves an overlapping click to the most-recently
        // added interactive region), so a click on the name text never
        // reached `row_resp` and the row never selected. A plain `Label`
        // has no sense of its own, so it doesn't shadow `row_resp`, and the
        // single interact below now sees clicks anywhere on the row,
        // name text included.
        let text_color = if dimmed {
            theme::TEXT_TERTIARY
        } else {
            theme::TEXT_PRIMARY
        };
        // 007-T4.5g — `.truncate()` elides at the *end*, and layer ids
        // share their prefix ("demo_film_strip_frame_1", …2, …3…), so in a
        // 200 pt browser four distinct layers all read "demo_…". The
        // hover is the escape hatch for any name too long for the column,
        // whatever the operator called it; the demos additionally carry
        // real `LayerConfig.name`s now so the common case doesn't need it.
        let hover = match output_badge_hover(outputs) {
            Some(note) => format!("{display_name}\n{note}"),
            None => display_name.clone(),
        };
        ui.put(
            name_rect,
            egui::Label::new(egui::RichText::new(&display_name).color(text_color)).truncate(),
        )
        .on_hover_text(hover);
    }

    // ── drag payload ─────────────────────────────────────────────────────
    row_resp.dnd_set_drag_payload(idx);

    // ── click resolution ─────────────────────────────────────────────────
    // Icon clicks (eye/solo/mute) win outright — they have their own small
    // interacts and already shadow `row_resp` inside their rects, but the
    // explicit check keeps `resolve_row_click`'s precedence order legible
    // and unit-testable without an egui `Ui`. Otherwise a double-click
    // starts an inline rename and a single click selects the row.
    let icon_clicked = eye_clicked || solo_clicked || mute_clicked;
    match resolve_row_click(icon_clicked, row_resp.double_clicked(), row_resp.clicked()) {
        RowClickAction::Select => cx.select(Selection::Layer(idx)),
        RowClickAction::StartRename => {
            let buf_key = ui.id().with(("browser_layers_rename_buf", idx));
            ui.memory_mut(|m| {
                m.data.insert_temp(renaming_key, Some(idx));
                m.data.insert_temp(buf_key, display_name);
                m.data.remove::<bool>(focused_key);
            });
        }
        RowClickAction::None => {}
    }

    // ── state toggles ────────────────────────────────────────────────────
    if eye_clicked {
        let m = cx.project.set_layer_enabled_mutation(idx, !enabled);
        cx.push_mutation(m);
    }
    if solo_clicked {
        let new_solo = next_solo(cx.project.solo, idx);
        let m = cx.project.set_solo_mutation(new_solo);
        cx.push_mutation(m);
    }
    if mute_clicked {
        let m = cx.project.set_layer_muted_mutation(idx, !muted);
        cx.push_mutation(m);
    }

    // ── right-click: delete ──────────────────────────────────────────────
    row_resp.context_menu(|ui| {
        if ui.button("Delete layer").clicked() {
            cx.push_mutation(Mutation::RemoveLayer { idx });
            ui.close();
        }
    });
}

/// 009-T4.3 — the browser row's output badge: `None` for the default
/// (projector + LEDs), otherwise a 3-letter tag for where the layer goes.
pub(crate) fn output_badge(o: LayerOutputs) -> Option<&'static str> {
    match o {
        LayerOutputs::BOTH => None,
        LayerOutputs::LEDS_ONLY => Some("LED"),
        LayerOutputs::PROJECTOR_ONLY => Some("PRJ"),
        _ => Some("OFF"),
    }
}

/// The hover line that explains [`output_badge`].
fn output_badge_hover(o: LayerOutputs) -> Option<&'static str> {
    match o {
        LayerOutputs::BOTH => None,
        LayerOutputs::LEDS_ONLY => Some("LEDs only — not on the projector"),
        LayerOutputs::PROJECTOR_ONLY => Some("Projector only — LEDs don't see it"),
        _ => Some("On no output — treated as muted"),
    }
}

/// One thin strip between (or above/below) rows that accepts a dropped
/// layer index and reorders. `target` is the insertion point in the
/// *current* (pre-drop) index space: `0` is above the first row, `n` is
/// below the last.
fn drop_zone(ui: &mut Ui, cx: &mut SectionCx, target: usize) {
    let dragging = egui::DragAndDrop::has_any_payload(ui.ctx());
    let h = if dragging { 8.0 } else { 3.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());

    if dragging {
        let hovering = resp.contains_pointer();
        let color = if hovering {
            theme::ACCENT
        } else {
            theme::ACCENT.linear_multiply(0.12)
        };
        ui.painter().rect_filled(rect, 0.0, color);
    }

    if let Some(from) = resp.dnd_release_payload::<usize>() {
        let from = *from;
        let to = reorder_target(from, target);
        for (i, j) in adjacent_swaps(from, to) {
            let m = cx.project.set_swap_layers_mutation(i, j);
            cx.push_mutation(m);
        }
        if to != from && matches!(cx.selection, Selection::Layer(i) if i == from) {
            cx.select(Selection::Layer(to));
        }
    }
}

// ── add flow ────────────────────────────────────────────────────────────

fn add_layer_menu(ui: &mut Ui, cx: &mut SectionCx) {
    ui.menu_button("+ Add layer \u{25BE}", |ui| {
        if ui.button("Image\u{2026}").clicked() {
            ui.close();
            if let Some(path) = crate::windows::file_dialogs::pick_image_to_add() {
                add_image_or_svg(cx, path);
            }
        }
        if ui.button("Video\u{2026}").clicked() {
            ui.close();
            if let Some(path) = crate::windows::file_dialogs::pick_video_to_add() {
                let id = layer_id_from_path(&path);
                let layer = schema::layer_from_video_path(id, path);
                add_layer(cx, layer);
            }
        }
        if ui.button("SVG\u{2026}").clicked() {
            ui.close();
            if let Some(path) = crate::windows::file_dialogs::pick_svg_to_add() {
                let id = layer_id_from_path(&path);
                let layer = schema::layer_from_svg_path(id, path);
                add_layer(cx, layer);
            }
        }
        // 007-T1.7 — "create only after choice" (006 §B0): this used to
        // build a fixed Ripple-Wash layer the instant the item was clicked.
        // It now just opens the modal picker; the picker itself pushes the
        // `AddLayer` mutation once the operator confirms a preset.
        if ui.button("FX preset\u{2026}").clicked() {
            ui.close();
            crate::ui::fx_picker::open(ui);
        }
        // 009-T2.5 — same "create only after choice" modal, over the
        // pattern registry.
        if ui.button("Pattern\u{2026}").clicked() {
            ui.close();
            crate::ui::pattern_picker::open(ui);
        }
        ui.separator();
        if ui.button("Scene wizard\u{2026}").clicked() {
            ui.close();
            cx.act(crate::ui::UiAction::RequestEnterSceneWizard);
        }
    });

    crate::ui::fx_picker::show(ui, cx);
    crate::ui::pattern_picker::show(ui, cx);
}

fn add_image_or_svg(cx: &mut SectionCx, path: std::path::PathBuf) {
    let id = layer_id_from_path(&path);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let layer = if ext == "svg" {
        schema::layer_from_svg_path(id, path)
    } else {
        schema::layer_from_image_path(id, path)
    };
    add_layer(cx, layer);
}

/// Push the `AddLayer` mutation and select the new layer immediately.
///
/// The new layer's index is known *before* the mutation is drained (it is
/// simply `project.layers.len()` right now — `app.rs` applies the queued
/// mutation, in order, later this frame), so this section can call
/// `cx.select` directly rather than round-tripping through a `UiAction`.
fn add_layer(cx: &mut SectionCx, layer: LayerConfig) {
    let position = cx.project.layers.len();
    let m = cx.project.set_add_layer_mutation(layer, position);
    cx.push_mutation(m);
    cx.select(Selection::Layer(position));
}

fn layer_id_from_path(path: &std::path::Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("layer")
        .to_string()
}

/// Generate a non-colliding id for a new FX layer: `fx_1`, `fx_2`, … .
/// Ported from `windows::layer_strip` unchanged. `pub(crate)` so
/// `ui::fx_picker` (007-T1.7's "New FX layer" modal) can reuse it instead of
/// duplicating the collision scan.
pub(crate) fn unique_fx_layer_id(cx: &SectionCx) -> String {
    let mut n = 1u32;
    loop {
        let candidate = format!("fx_{n}");
        if !cx.project.layers.iter().any(|l| l.id == candidate) {
            return candidate;
        }
        n += 1;
    }
}

// ── pure helpers (unit-tested below) ────────────────────────────────────

/// What a click on a layer row should do, once icon clicks (eye/solo/mute)
/// have been ruled out. Extracted from `layer_row` so the precedence order —
/// an icon click wins outright, then a double-click starts a rename, then a
/// plain click selects — is unit-testable without an egui `Ui`.
///
/// This exists because of a real bug (007-T1.7): the row used to run a
/// *second* `ui.interact` over just the name-text sub-rect to detect a
/// double-click there, and that second interact shadowed the row's own
/// click response for anything under it — so clicking the name text (as
/// opposed to the glyph/thumbnail margin) never selected the row. The fix is
/// one interact for the whole row; this function is the branch that used to
/// be inlined at the call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowClickAction {
    /// Nothing to do — no relevant click this frame, or an icon consumed it.
    None,
    /// A plain click on the row: make it the selection.
    Select,
    /// A double-click on the row: enter inline rename.
    StartRename,
}

/// Resolve one frame's row-click state into a [`RowClickAction`].
pub fn resolve_row_click(
    icon_clicked: bool,
    double_clicked: bool,
    clicked: bool,
) -> RowClickAction {
    if icon_clicked {
        RowClickAction::None
    } else if double_clicked {
        RowClickAction::StartRename
    } else if clicked {
        RowClickAction::Select
    } else {
        RowClickAction::None
    }
}

/// Compute the next `Project.solo` value when the operator clicks the `S`
/// icon on `clicked_idx`. Ported from `windows::layer_strip` unchanged.
///
/// - If `current == Some(clicked_idx)` → un-solo (`None`).
/// - Otherwise → solo this layer (`Some(clicked_idx)`), implicitly clearing
///   any prior solo because `Project.solo` is a single `Option<usize>`.
pub fn next_solo(current: Option<usize>, clicked_idx: usize) -> Option<usize> {
    if current == Some(clicked_idx) {
        None
    } else {
        Some(clicked_idx)
    }
}

/// Build the `SetLayerName` mutation for committing a rename, or `None` when
/// the text is unchanged from `old` (no-op — nothing to undo).
///
/// Empty (or whitespace-only) text clears the name, falling back to `id` via
/// `LayerConfig::display_name`.
pub fn rename_mutation(layer_idx: usize, old: &Option<String>, text: &str) -> Option<Mutation> {
    let trimmed = text.trim();
    let new = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    };
    if new == *old {
        return None;
    }
    Some(Mutation::SetLayerName(SetLayerName {
        layer_idx,
        new,
        old: old.clone(),
    }))
}

/// Map a drop onto `drop_idx` (insertion point in the *current* index
/// space, `0..=n`) to the final index the dragged layer (`from`) should end
/// up at, using ordinary "remove then insert" semantics: dropping before
/// where you started, or right after yourself, is a no-op.
pub fn reorder_target(from: usize, drop_idx: usize) -> usize {
    if drop_idx <= from {
        drop_idx
    } else {
        drop_idx - 1
    }
}

/// Decompose a move from `from` to `to` into a sequence of adjacent swaps
/// (each `(i, i + 1)`), applied in order, that produces the same result as
/// removing the element at `from` and re-inserting it at `to`. Existing
/// mutations only give us pairwise `SwapLayers` — this is what lets drag
/// reorder "emit it repeatedly" (007-T1.2 task note) instead of adding a new
/// `MoveLayer` mutation.
pub fn adjacent_swaps(from: usize, to: usize) -> Vec<(usize, usize)> {
    if to > from {
        (from..to).map(|i| (i, i + 1)).collect()
    } else if to < from {
        (to..from).rev().map(|i| (i, i + 1)).collect()
    } else {
        Vec::new()
    }
}

// ── tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── 009-T4.3 output badge ───────────────────────────────────────────

    #[test]
    fn output_badge_marks_every_non_default_combination() {
        assert_eq!(output_badge(LayerOutputs::BOTH), None);
        assert_eq!(output_badge(LayerOutputs::LEDS_ONLY), Some("LED"));
        assert_eq!(output_badge(LayerOutputs::PROJECTOR_ONLY), Some("PRJ"));
        let none = LayerOutputs {
            projector: false,
            leds: false,
        };
        assert_eq!(output_badge(none), Some("OFF"));
        for o in [LayerOutputs::LEDS_ONLY, LayerOutputs::PROJECTOR_ONLY, none] {
            assert!(output_badge_hover(o).is_some());
        }
        assert!(output_badge_hover(LayerOutputs::BOTH).is_none());
    }

    // ── resolve_row_click (007-T1.7 name-click-doesn't-select fix) ───────

    #[test]
    fn resolve_row_click_icon_wins_over_everything() {
        assert_eq!(resolve_row_click(true, true, true), RowClickAction::None);
        assert_eq!(resolve_row_click(true, false, true), RowClickAction::None);
        assert_eq!(resolve_row_click(true, true, false), RowClickAction::None);
    }

    #[test]
    fn resolve_row_click_double_click_starts_rename() {
        assert_eq!(
            resolve_row_click(false, true, true),
            RowClickAction::StartRename
        );
        assert_eq!(
            resolve_row_click(false, true, false),
            RowClickAction::StartRename
        );
    }

    #[test]
    fn resolve_row_click_plain_click_selects() {
        assert_eq!(
            resolve_row_click(false, false, true),
            RowClickAction::Select
        );
    }

    #[test]
    fn resolve_row_click_no_input_is_noop() {
        assert_eq!(resolve_row_click(false, false, false), RowClickAction::None);
    }

    // ── next_solo (ported from windows::layer_strip) ────────────────────

    #[test]
    fn next_solo_clears_current() {
        assert_eq!(next_solo(Some(1), 1), None);
    }

    #[test]
    fn next_solo_sets_new() {
        assert_eq!(next_solo(None, 2), Some(2));
    }

    #[test]
    fn next_solo_switches_to_new_layer() {
        assert_eq!(next_solo(Some(0), 2), Some(2));
    }

    // ── kind_glyph ────────────────────────────────────────────────────────

    #[test]
    fn kind_glyph_covers_every_variant() {
        use crate::project::schema::LayerKind;
        use std::path::PathBuf;

        let cases: Vec<(LayerKind, &str)> = vec![
            (
                LayerKind::Svg {
                    svg_path: PathBuf::from("a.svg"),
                },
                "\u{25C7}",
            ),
            (
                schema::layer_from_image_path("i", PathBuf::from("a.png")).kind,
                "\u{25A3}",
            ),
            (
                schema::layer_from_video_path("v", PathBuf::from("a.mp4")).kind,
                "\u{25B6}",
            ),
            (
                schema::layer_from_fx_preset(
                    "f",
                    crate::render::fx_presets::RIPPLE_WASH_PRESET_ID,
                    Default::default(),
                    0,
                )
                .kind,
                "\u{25C8}",
            ),
        ];
        for (kind, expected) in cases {
            assert_eq!(kind_glyph(&kind), expected, "mismatch for {kind:?}");
        }
        // Ndi has no public constructor handy in this module; covered by
        // exhaustiveness of the match in `primitives::kind_glyph` itself
        // (a missing arm is a compile error, not a silent gap).
    }

    // ── rename_mutation ──────────────────────────────────────────────────

    #[test]
    fn rename_mutation_none_when_unchanged() {
        let old = Some("Backdrop".to_string());
        assert!(rename_mutation(0, &old, "Backdrop").is_none());
    }

    #[test]
    fn rename_mutation_none_when_both_empty() {
        assert!(rename_mutation(0, &None, "").is_none());
        assert!(rename_mutation(0, &None, "   ").is_none());
    }

    #[test]
    fn rename_mutation_sets_name() {
        let old = None;
        let m = rename_mutation(2, &old, "Back wall").expect("should produce a mutation");
        match m {
            Mutation::SetLayerName(s) => {
                assert_eq!(s.layer_idx, 2);
                assert_eq!(s.new, Some("Back wall".to_string()));
                assert_eq!(s.old, None);
            }
            _ => panic!("expected SetLayerName"),
        }
    }

    #[test]
    fn rename_mutation_empty_text_clears_name() {
        let old = Some("Logo".to_string());
        let m = rename_mutation(1, &old, "  ").expect("should produce a mutation");
        match m {
            Mutation::SetLayerName(s) => {
                assert_eq!(s.new, None);
                assert_eq!(s.old, Some("Logo".to_string()));
            }
            _ => panic!("expected SetLayerName"),
        }
    }

    #[test]
    fn rename_mutation_trims_whitespace() {
        let m = rename_mutation(0, &None, "  Logo  ").expect("should produce a mutation");
        match m {
            Mutation::SetLayerName(s) => assert_eq!(s.new, Some("Logo".to_string())),
            _ => panic!("expected SetLayerName"),
        }
    }

    // ── reorder_target / adjacent_swaps ──────────────────────────────────

    #[test]
    fn reorder_target_drop_before_self_is_noop() {
        assert_eq!(reorder_target(2, 2), 2);
    }

    #[test]
    fn reorder_target_drop_right_after_self_is_noop() {
        assert_eq!(reorder_target(2, 3), 2);
    }

    #[test]
    fn reorder_target_drop_earlier() {
        // Move layer 3 to above layer 1 (drop_idx = 1).
        assert_eq!(reorder_target(3, 1), 1);
    }

    #[test]
    fn reorder_target_drop_later() {
        // Move layer 1 to below layer 3, in a 5-layer list: dropping just
        // above index 4 (drop_idx = 4) lands it at final index 3.
        assert_eq!(reorder_target(1, 4), 3);
    }

    #[test]
    fn reorder_target_drop_after_last() {
        // 4 layers (indices 0..=3); "drop after last" is drop_idx == 4.
        assert_eq!(reorder_target(0, 4), 3);
    }

    #[test]
    fn adjacent_swaps_noop_when_equal() {
        assert_eq!(adjacent_swaps(2, 2), Vec::new());
    }

    #[test]
    fn adjacent_swaps_move_forward() {
        assert_eq!(adjacent_swaps(1, 3), vec![(1, 2), (2, 3)]);
    }

    #[test]
    fn adjacent_swaps_move_backward() {
        assert_eq!(adjacent_swaps(4, 1), vec![(3, 4), (2, 3), (1, 2)]);
    }

    #[test]
    fn adjacent_swaps_apply_matches_remove_insert() {
        // Sanity: applying the swap sequence to a Vec produces the same
        // result as `v.remove(from); v.insert(to, item);` for every (from,
        // drop_idx) pair in a 5-element list.
        for from in 0..5usize {
            for drop_idx in 0..=5usize {
                let to = reorder_target(from, drop_idx);
                let mut swapped: Vec<char> = "abcde".chars().collect();
                for (i, j) in adjacent_swaps(from, to) {
                    swapped.swap(i, j);
                }

                let mut expected: Vec<char> = "abcde".chars().collect();
                let item = expected.remove(from);
                expected.insert(to, item);

                assert_eq!(swapped, expected, "from={from} drop_idx={drop_idx} to={to}");
            }
        }
    }
}
