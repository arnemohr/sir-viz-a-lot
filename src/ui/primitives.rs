//! 007-T0.5 / T1.9 — the widget vocabulary every `src/ui/` surface is built from.
//!
//! Spec §8: one visual system. A section is a **card**; a control is a **row**
//! (`label · track · value+unit`, 26 px, hover background); a piece of metadata
//! is a **chip**; a shortcut is a **kbd**. If a new surface needs something
//! that is not here, add it here rather than hand-rolling it locally — the
//! reason the v3 panels drifted (006 §B4, §B12) is that every section invented
//! its own row.
//!
//! **Row grammar (007-T1.9).** Every value row is `label (88 px, fixed,
//! `TEXT_SECONDARY`) · control (elastic) · value+unit (64 px, fixed,
//! `TEXT_PRIMARY`)`. Double-click on the label *or* the value resets to the
//! row's `default`, when one is given. The value is always a scrubbable
//! [`egui::DragValue`] — never static text. A row whose term has a glossary
//! entry shows it on hover over the label (`glossary::glossary_hover`), the
//! same copy [`crate::windows::glossary::glossary_label`] shows next to a
//! section header, minus the standalone `?` marker (rows are too narrow for
//! a second glyph).
//!
//! **Value-commit contract.** [`slider_row`], [`drag_row`] and
//! [`modulator_row`] follow the staged pattern from the pre-007
//! `control_panel::command_slider`: while the operator drags, only a
//! per-widget staged copy in egui memory moves; the project field is
//! untouched and the helper returns `None`. On release (or a text-edit /
//! scroll commit, or a double-click reset) they return `Some(new)` exactly
//! once, and the caller turns that into a `Mutation`. This is what keeps one
//! drag from pushing 60 undo entries a second. [`resolve_row_edit`] is the
//! pure decision function behind that contract — kept free of `egui::Ui` so
//! it can be unit-tested directly.

use egui::Ui;

use crate::modulators::Modulator;
use crate::project::schema::{LayerConfig, LayerKind};
use crate::ui::Selection;
use crate::windows::glossary::{self, GlossaryTerm};
use crate::windows::theme;

/// Fixed width of the label column in every row primitive (spec §8).
pub const LABEL_COL_W: f32 = 88.0;
/// Fixed width of the value(+unit) column in every row primitive.
pub const VALUE_COL_W: f32 = 64.0;
/// Fixed width of the trailing binding-chip slot in [`modulator_row`].
pub const CHIP_COL_W: f32 = 18.0;

// ---------------------------------------------------------------------------
// Pure helpers — unit-tested directly, no `egui::Ui` required.
// ---------------------------------------------------------------------------

/// The staged-commit decision behind every row primitive.
///
/// * `staged` — the value currently parked in egui memory from an in-progress
///   drag, if any (unused for the decision itself; kept in the signature so
///   the call site's intent is documented at every call — "yes, I know a drag
///   may be in flight").
/// * `released` — `Some(v)` the frame a drag stops, a slider/dragvalue
///   `changed()`s from a text edit or scroll, i.e. a value is ready to commit.
/// * `double_clicked` — the label or the value was double-clicked this frame.
/// * `default` — the row's reset target, if it has one.
///
/// Returns `Some(new_value)` exactly once per commit; `None` while a drag is
/// still in flight or nothing changed.
pub fn resolve_row_edit(
    staged: Option<f32>,
    released: Option<f32>,
    double_clicked: bool,
    default: Option<f32>,
) -> Option<f32> {
    if double_clicked {
        return default;
    }
    if let Some(v) = released {
        return Some(v);
    }
    let _ = staged; // drag in flight (or nothing happened) — no commit yet.
    None
}

/// Format a value for the row's value column, rounded per `unit`.
///
/// Rounding rules (007-T1.9): pixel/angle/frequency-like units read as whole
/// numbers to the operator (a projector doesn't care about sub-pixel
/// display, only sub-pixel *storage*); time-like units keep enough precision
/// to distinguish beat subdivisions and short fades; anything else gets two
/// decimals, trimmed of a trailing `.00`.
pub fn format_value(v: f32, unit: &str) -> String {
    match unit.trim() {
        "px" => format!("{:.0} px", v.round()),
        "%" => format!("{:.0}%", v.round()),
        "\u{00B0}" => format!("{:.0}\u{00B0}", v.round()),
        "Hz" => format!("{v:.1} Hz"),
        "s" => format!("{v:.2} s"),
        "beats" => format!("{v:.2} beats"),
        "" => {
            let s = format!("{v:.2}");
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        }
        other => format!("{v:.2} {other}"),
    }
}

// ---------------------------------------------------------------------------
// Containers
// ---------------------------------------------------------------------------

/// One **section card**: an accent-titled collapsing header on a `BG_DEEP`
/// frame inset into the `BG_PANEL` side panel.
///
/// `id` is a stable salt — keep it fixed across renames so the operator's
/// open/closed state survives a label change (the v3 panels lost theirs every
/// time a heading was reworded).
pub fn section_card<R>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    default_open: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let mut out = None;
    theme::section_frame().show(ui, |ui| {
        let header = egui::RichText::new(title).color(theme::ACCENT).strong();
        egui::CollapsingHeader::new(header)
            .id_salt(id)
            .default_open(default_open)
            .show(ui, |ui| {
                out = Some(add(ui));
            });
    });
    ui.add_space(theme::SP_2);
    out
}

/// One control **row**: fixed [`theme::ROW_H`] height with a hover background,
/// laid out left-to-right. Everything inside gets the same baseline, so a
/// column of rows reads as a table rather than a stack of widgets.
///
/// General-purpose escape hatch for a row shape none of `slider_row` /
/// `drag_row` / `toggle_row` / `combo_row` / `color_row` / `modulator_row`
/// cover (e.g. a label next to a button, not a value editor) — every value
/// row above is built out of this same hover-background contract.
#[allow(dead_code)] // no non-value row has needed the escape hatch yet
pub fn row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let bg = ui.painter().add(egui::Shape::Noop);
    let inner = ui
        .horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            add(ui)
        })
        .inner;
    // Paint the hover background *behind* the row's contents by patching the
    // placeholder shape reserved above.
    let rect = ui.min_rect();
    if ui.rect_contains_pointer(rect) {
        ui.painter().set(
            bg,
            egui::Shape::rect_filled(rect, egui::CornerRadius::same(3), theme::BG_RAISED),
        );
    }
    inner
}

/// The fixed-width label cell shared by every row primitive. Attaches the
/// glossary hover when `hover` names a term, mirroring
/// [`crate::windows::glossary::glossary_label`] minus its standalone `?`.
fn label_cell(ui: &mut Ui, label: &str, hover: Option<GlossaryTerm>) -> egui::Response {
    let resp = ui.add_sized(
        [LABEL_COL_W, theme::ROW_H],
        egui::Label::new(egui::RichText::new(label).color(theme::TEXT_SECONDARY))
            .sense(egui::Sense::click()),
    );
    glossary::glossary_hover(resp, hover)
}

/// The staged-commit slider/drag-value pair shared by [`slider_row`],
/// [`drag_row`] and [`modulator_row`]'s Static-value line. `show_track`
/// draws the elastic middle [`egui::Slider`] (value-only rows skip it — the
/// [`egui::DragValue`] alone is their whole control).
#[allow(clippy::too_many_arguments)]
fn value_cell(
    ui: &mut Ui,
    id: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    unit: &str,
    default: Option<f32>,
    show_track: bool,
    trailing_reserved: f32,
) -> Option<f32> {
    let staged_id = ui.id().with("rmap_row_value").with(id);
    let staged: Option<f32> = ui.memory(|m| m.data.get_temp::<f32>(staged_id));
    let mut shown = staged.unwrap_or(value);
    let span = (range.end() - range.start()).abs();
    let speed = (span / 200.0).max(0.001);

    let mut double_clicked = false;
    let mut dragging = false;
    let mut released: Option<f32> = None;

    if show_track {
        let remaining =
            (ui.available_width() - VALUE_COL_W - trailing_reserved - ui.spacing().item_spacing.x)
                .max(24.0);
        let track = ui.add_sized(
            [remaining, theme::ROW_H],
            // `Edits`, not egui's default `Always`: a stored value outside
            // the row's range (a hand-edited file, or another surface such
            // as the stage rotate handle producing 274°) must be *shown*,
            // not silently clamped — `Always` rewrites it and reports
            // `changed()` every frame, i.e. a phantom commit nobody made.
            egui::Slider::new(&mut shown, range.clone())
                .clamping(egui::SliderClamping::Edits)
                .show_value(false),
        );
        double_clicked |= track.double_clicked();
        dragging |= track.dragged();
        if track.drag_stopped() || track.changed() {
            released = Some(shown);
        }
    }

    let val = ui.add_sized(
        [VALUE_COL_W, theme::ROW_H],
        egui::DragValue::new(&mut shown)
            .range(range.clone())
            // Same rule as the slider above: never clamp a value the
            // operator didn't touch. With egui's default (`true`) an
            // out-of-range stored value is clamped *and* marked changed on
            // every frame, so the row emits a mutation built from whatever
            // the project holds — including a stage drag's live,
            // not-yet-committed placement, whose undo entry it then
            // invalidates (the `SetFixturePlacement stale Reverse` crash).
            .clamp_existing_to_range(false)
            .speed(speed)
            .custom_formatter(move |v, _| format_value(v as f32, unit))
            .custom_parser(|s| {
                s.chars()
                    .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                    .collect::<String>()
                    .parse::<f64>()
                    .ok()
            }),
    );
    double_clicked |= val.double_clicked();
    dragging |= val.dragged();
    if val.drag_stopped() || val.changed() {
        released = Some(shown);
    }

    let committed = resolve_row_edit(staged, released, double_clicked, default);

    if dragging && !double_clicked {
        ui.memory_mut(|m| m.data.insert_temp(staged_id, shown));
        return None;
    }
    ui.memory_mut(|m| m.data.remove::<f32>(staged_id));
    committed.filter(|c| (c - value).abs() > 1e-6)
}

// ---------------------------------------------------------------------------
// Value rows
// ---------------------------------------------------------------------------

/// `label · track · value+unit` slider row (spec §8).
///
/// * the value on the right is a scrubbable [`egui::DragValue`], not static text;
/// * **double-click on the label or the value resets to `default`** (a no-op
///   when `default` is `None`);
/// * emits on release, per the value-commit contract in the module docs;
/// * `hover` attaches the glossary definition to the label when the row has
///   a matching [`GlossaryTerm`].
#[allow(clippy::too_many_arguments)]
pub fn slider_row(
    ui: &mut Ui,
    id: &str,
    label: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    unit: &str,
    default: Option<f32>,
    hover: Option<GlossaryTerm>,
) -> Option<f32> {
    let mut committed = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        label_cell(ui, label, hover);
        committed = value_cell(ui, id, value, range, unit, default, true, 0.0);
    });
    committed
}

/// Numeric-only sibling of [`slider_row`] for values with no meaningful track
/// (positions, channel numbers, counts). Same commit + reset contract.
#[allow(clippy::too_many_arguments)]
pub fn drag_row(
    ui: &mut Ui,
    id: &str,
    label: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    unit: &str,
    default: Option<f32>,
    hover: Option<GlossaryTerm>,
) -> Option<f32> {
    let mut committed = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        label_cell(ui, label, hover);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            committed = value_cell(ui, id, value, range, unit, default, false, 0.0);
        });
    });
    committed
}

/// The staged-commit decision behind [`optional_drag_row`] — pure, like
/// [`resolve_row_edit`], so it's unit-testable without an `egui::Ui`.
///
/// * `checkbox_toggled_to` — `Some(now_enabled)` the frame the row's
///   checkbox changes; `None` otherwise.
/// * `inherited` — the value to seed the override with the instant the
///   operator ticks the checkbox on (spec: "unticked means inherit, and the
///   inherited value is shown").
/// * `inner_committed` — `Some(v)` the frame the inner drag value commits
///   (only meaningful while the row is already enabled — a disabled row has
///   no inner widget to commit from).
///
/// Returns `Some(Option<f32>)` — the new `Option<f32>` field value — exactly
/// once per commit: toggling the checkbox always wins over a same-frame
/// inner commit (there can't be one — the inner widget doesn't exist the
/// frame the checkbox flips — but the precedence mirrors
/// `resolve_row_edit`'s "reset beats release" rule for the same reason: a
/// structural change should never be shadowed by a value one).
pub fn resolve_optional_drag_row(
    checkbox_toggled_to: Option<bool>,
    inherited: f32,
    inner_committed: Option<f32>,
) -> Option<Option<f32>> {
    if let Some(now_enabled) = checkbox_toggled_to {
        return Some(now_enabled.then_some(inherited));
    }
    inner_committed.map(Some)
}

/// `label` (as a checkbox) · value+unit, for a per-object override of a
/// show-wide default (007-T1.9 loose end — `output.rs`'s gamma/brightness/
/// contrast overrides and edge-blend overlap hand-rolled this before).
///
/// Unticked: the row shows `"inherits {inherited}"` in `TEXT_TERTIARY`, no
/// editable value — there is nothing to scrub because there is no override.
/// Ticked: the value column becomes the usual scrubbable [`egui::DragValue`]
/// (via the same [`value_cell`] every other row uses), seeded with
/// `inherited` the instant the checkbox turns on so the operator edits from
/// "what it would otherwise be", not a bare 0.
///
/// Returns `Some(new)` — the new `Option<f32>` for the field — on a
/// checkbox flip or a value commit; see [`resolve_optional_drag_row`] for
/// the exactly-once-per-frame contract.
pub fn optional_drag_row(
    ui: &mut Ui,
    id: &str,
    label: &str,
    value: Option<f32>,
    inherited: f32,
    range: std::ops::RangeInclusive<f32>,
    unit: &str,
) -> Option<Option<f32>> {
    let mut enabled = value.is_some();
    let mut checkbox_toggled_to = None;
    let mut inner_committed = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        let resp = ui.add_sized(
            [LABEL_COL_W, theme::ROW_H],
            egui::Checkbox::new(&mut enabled, label),
        );
        if resp.changed() {
            checkbox_toggled_to = Some(enabled);
        }
        ui.with_layout(
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| match value {
                Some(v) => {
                    inner_committed = value_cell(ui, id, v, range.clone(), unit, None, false, 0.0);
                }
                None => {
                    ui.label(
                        egui::RichText::new(format!("inherits {}", format_value(inherited, unit)))
                            .small()
                            .color(theme::TEXT_TERTIARY),
                    );
                }
            },
        );
    });
    resolve_optional_drag_row(checkbox_toggled_to, inherited, inner_committed)
}

/// Boolean row: `label` left, checkbox right. Same fixed label column as
/// every other row so a toggle sits flush with the sliders above/below it.
pub fn toggle_row(
    ui: &mut Ui,
    label: &str,
    value: bool,
    hover: Option<GlossaryTerm>,
) -> Option<bool> {
    let mut committed = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        label_cell(ui, label, hover);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut shown = value;
            let resp = ui.checkbox(&mut shown, "");
            if resp.changed() && shown != value {
                committed = Some(shown);
            }
        });
    });
    committed
}

/// 009-T4.3 — `label` left, a run of independent on/off buttons right
/// (`Shows on: Projector · LEDs`). `items` is `(text, on, hover)`, drawn
/// left-to-right in the order given; returns the index of the button the
/// operator clicked this frame (the caller flips it and pushes one mutation).
pub fn toggle_set_row(
    ui: &mut Ui,
    label: &str,
    items: &[(&str, bool, &str)],
    hover: Option<GlossaryTerm>,
) -> Option<usize> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        label_cell(ui, label, hover);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Right-to-left layout: add in reverse so they read in order.
            for (i, &(text, on, tip)) in items.iter().enumerate().rev() {
                if ui
                    .add(egui::Button::selectable(on, text))
                    .on_hover_text(tip)
                    .clicked()
                {
                    clicked = Some(i);
                }
            }
        });
    });
    clicked
}

/// Enumerated-choice row: `label` left, combo box right. `options` is
/// `(value, operator-facing text)`; returns `Some(new)` when the operator
/// picks a different entry.
pub fn combo_row<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    label: &str,
    current: T,
    options: &[(T, &str)],
    hover: Option<GlossaryTerm>,
) -> Option<T> {
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        label_cell(ui, label, hover);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let current_label = options
                .iter()
                .find(|(v, _)| *v == current)
                .map(|(_, l)| *l)
                .unwrap_or("");
            egui::ComboBox::from_id_salt(ui.id().with("rmap_combo_row").with(id))
                .selected_text(current_label)
                .show_ui(ui, |ui| {
                    for &(val, text) in options {
                        let is_current = val == current;
                        if ui.selectable_label(is_current, text).clicked() && !is_current {
                            picked = Some(val);
                        }
                    }
                });
        });
    });
    picked
}

/// Colour row: `label` left, sRGB colour swatch right. Returns `Some(new)`
/// when the operator commits a different colour.
pub fn color_row(
    ui: &mut Ui,
    label: &str,
    color: [u8; 3],
    hover: Option<GlossaryTerm>,
) -> Option<[u8; 3]> {
    let mut committed = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        label_cell(ui, label, hover);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut rgb = color;
            if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).changed() && rgb != color {
                committed = Some(rgb);
            }
        });
    });
    committed
}

// ---------------------------------------------------------------------------
// Modulator row — slider_row + a binding chip (spec §4 Bindings)
// ---------------------------------------------------------------------------

/// Compact glyph for the trailing binding chip: `\u{266A}` (audio), `MIDI`,
/// `OSC`, `\u{00F7}n` (BPM divisor), `~` (free-running LFO), or `\u{00B7}`
/// (fixed value — not bound, click to bind).
fn modulator_chip_text(m: &Modulator) -> String {
    match m {
        Modulator::Static(_) => "\u{00B7}".to_string(),
        Modulator::Audio { .. } => "\u{266A}".to_string(),
        Modulator::MidiBound { .. } => "MIDI".to_string(),
        Modulator::OscBound { .. } => "OSC".to_string(),
        Modulator::DjLink { .. } => "DJ".to_string(),
        Modulator::Bpm { divisor, .. } => format!("\u{00F7}{divisor:.0}"),
        Modulator::Sine { .. } | Modulator::Triangle { .. } | Modulator::Noise { .. } => {
            "~".to_string()
        }
    }
}

/// Chip colour by source family: live inputs (audio / MIDI / OSC) are the
/// accent, clock-derived and free-running shapes are secondary, unbound
/// (fixed) is tertiary. Mirrors `inspector::bindings::chip_color`.
fn modulator_chip_color(m: &Modulator) -> egui::Color32 {
    match m {
        Modulator::Audio { .. }
        | Modulator::MidiBound { .. }
        | Modulator::OscBound { .. }
        | Modulator::DjLink { .. } => theme::ACCENT_DIM,
        Modulator::Static(_) => theme::TEXT_TERTIARY,
        _ => theme::TEXT_SECONDARY,
    }
}

/// Short live-value summary shown in the value column for a non-`Static`
/// modulator (its value column isn't directly editable — the shape's own
/// parameters render as rows underneath).
fn modulator_summary(m: &Modulator) -> String {
    match m {
        Modulator::Static(v) => format!("{v:.2}"),
        Modulator::Sine { period_s, .. } => format!("sine {period_s:.2}s"),
        Modulator::Triangle { period_s, .. } => format!("tri {period_s:.2}s"),
        Modulator::Noise { period_s, .. } => format!("noise {period_s:.2}s"),
        Modulator::Bpm { divisor, .. } => format!("bpm \u{00F7}{divisor:.0}"),
        Modulator::Audio { band, .. } => format!("audio b{band}"),
        Modulator::OscBound { addr, .. } => addr.clone(),
        Modulator::MidiBound { cc, channel, .. } => format!("cc{cc}/ch{}", channel + 1),
        Modulator::DjLink { source, .. } => source.label(),
    }
}

/// `slider_row` for a [`Modulator`]-typed parameter, plus a trailing 18 px
/// binding chip that opens the binding picker popup. This is how a
/// modulatable effect-node parameter exposes MIDI/OSC/audio/BPM binding
/// (spec §4 Bindings) without a second widget row: right-click the label to
/// arm MIDI-learn, or click the chip to pick a source explicitly.
///
/// Returns `Some(new_modulator)` on a binding-source switch, a Static value
/// commit, or a sub-parameter commit (period, amp, phase, offset, …) —
/// exactly one per frame, per the value-commit contract.
#[allow(clippy::too_many_arguments)]
pub fn modulator_row(
    ui: &mut Ui,
    id: &str,
    label: &str,
    m: &Modulator,
    range: std::ops::RangeInclusive<f32>,
    unit: &str,
    default: Option<f32>,
    hover: Option<GlossaryTerm>,
    learn: crate::controls::midi_learn::LearnTarget,
) -> Option<Modulator> {
    use crate::windows::components::binding_picker::{BindingSource, binding_picker};

    let mut new_modulator: Option<Modulator> = None;

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);

        let label_resp = label_cell(ui, label, hover);
        label_resp.context_menu(|ui| {
            if ui.button("Learn next MIDI CC").clicked() {
                let scale = range.end() - range.start();
                let offset = *range.start();
                crate::controls::midi_learn::arm(learn.clone(), scale, offset);
                ui.close();
            }
        });

        if crate::controls::midi_learn::is_armed_for(&learn) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
            let t = ui.input(|i| i.time);
            let alpha = ((t * std::f64::consts::TAU).sin() * 0.5 + 0.5) as f32;
            let warm =
                egui::Color32::from_rgba_unmultiplied(0xd0, 0xa0, 0x40, (alpha * 255.0) as u8);
            ui.colored_label(warm, "\u{25CF}");
        }

        // Left-to-right, same as `slider_row`: track, then value, then the
        // trailing chip — *not* a nested right-to-left layout, which would
        // reverse track/value/chip into chip/value/track.
        let chip_reserved = CHIP_COL_W + ui.spacing().item_spacing.x;
        if let Modulator::Static(v) = m {
            if let Some(new) = value_cell(
                ui,
                id,
                *v,
                range.clone(),
                unit,
                default,
                true,
                chip_reserved,
            ) {
                new_modulator = Some(Modulator::Static(new));
            }
        } else {
            let remaining = (ui.available_width() - chip_reserved).max(24.0);
            ui.add_sized(
                [remaining, theme::ROW_H],
                egui::Label::new(
                    egui::RichText::new(modulator_summary(m))
                        .small()
                        .color(theme::TEXT_TERTIARY),
                ),
            );
        }

        // Binding chip, far right — click opens the source picker.
        let current = BindingSource::from_modulator(m);
        let glyph = modulator_chip_text(m);
        let hover_text = crate::ui::inspector::bindings::chip_label(m)
            .unwrap_or_else(|| "fixed value \u{2014} click to bind".to_string());
        // Fixed-width chip slot (spec: 18 px) so the column lines up
        // regardless of glyph width (`\u{00B7}` vs `MIDI` vs `\u{00F7}4`).
        let chip_resp = ui
            .allocate_ui(egui::vec2(CHIP_COL_W, theme::ROW_H), |ui| {
                chip(ui, &glyph, modulator_chip_color(m))
            })
            .inner
            .on_hover_text(hover_text);
        egui::Popup::from_toggle_button_response(&chip_resp)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                if let Some(new_source) = binding_picker(ui, (id, "mod_row_picker"), current) {
                    new_modulator = Some(crate::windows::control_panel::modulator_for_source(
                        new_source, &range,
                    ));
                }
            });
    });

    if new_modulator.is_none() {
        new_modulator = modulator_row_params(ui, id, m, range);
    }
    new_modulator
}

/// The per-variant parameter rows underneath a [`modulator_row`]'s header —
/// `period`/`amp`/`phase`/`offset` for the free-running shapes, the BPM
/// divisor combo, the audio band picker. Static has nothing further to show
/// (its one value lives in the header); OSC/MIDI show a read-only summary —
/// their live address/CC comes from the learn flow or the picker, not a
/// hand-typed row.
fn modulator_row_params(
    ui: &mut Ui,
    id: &str,
    m: &Modulator,
    range: std::ops::RangeInclusive<f32>,
) -> Option<Modulator> {
    let span = range.end() - range.start();
    let mid = (range.start() + range.end()) * 0.5;
    let mut new_modulator: Option<Modulator> = None;

    macro_rules! commit {
        ($e:expr) => {
            if new_modulator.is_none() {
                new_modulator = Some($e);
            }
        };
    }

    match m {
        Modulator::Static(_) => {}
        Modulator::Sine {
            period_s,
            amp,
            phase,
            offset,
        } => {
            let (period_s, amp, phase, offset) = (*period_s, *amp, *phase, *offset);
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_period"),
                "Period",
                period_s,
                0.05..=10.0,
                "s",
                Some(1.0),
                None,
            ) {
                commit!(Modulator::Sine {
                    period_s: new,
                    amp,
                    phase,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_amp"),
                "Amp",
                amp,
                0.0..=span,
                "",
                Some(span * 0.5),
                None,
            ) {
                commit!(Modulator::Sine {
                    period_s,
                    amp: new,
                    phase,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_phase"),
                "Phase",
                phase,
                0.0..=std::f32::consts::TAU,
                "",
                Some(0.0),
                None,
            ) {
                commit!(Modulator::Sine {
                    period_s,
                    amp,
                    phase: new,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_offset"),
                "Offset",
                offset,
                range.clone(),
                "",
                Some(mid),
                None,
            ) {
                commit!(Modulator::Sine {
                    period_s,
                    amp,
                    phase,
                    offset: new
                });
            }
        }
        Modulator::Triangle {
            period_s,
            amp,
            offset,
        } => {
            let (period_s, amp, offset) = (*period_s, *amp, *offset);
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_period"),
                "Period",
                period_s,
                0.05..=10.0,
                "s",
                Some(1.0),
                None,
            ) {
                commit!(Modulator::Triangle {
                    period_s: new,
                    amp,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_amp"),
                "Amp",
                amp,
                0.0..=span,
                "",
                Some(span * 0.5),
                None,
            ) {
                commit!(Modulator::Triangle {
                    period_s,
                    amp: new,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_offset"),
                "Offset",
                offset,
                range.clone(),
                "",
                Some(mid),
                None,
            ) {
                commit!(Modulator::Triangle {
                    period_s,
                    amp,
                    offset: new
                });
            }
        }
        Modulator::Noise {
            period_s,
            amp,
            offset,
        } => {
            let (period_s, amp, offset) = (*period_s, *amp, *offset);
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_period"),
                "Period",
                period_s,
                0.05..=10.0,
                "s",
                Some(1.0),
                None,
            ) {
                commit!(Modulator::Noise {
                    period_s: new,
                    amp,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_amp"),
                "Amp",
                amp,
                0.0..=span,
                "",
                Some(span * 0.5),
                None,
            ) {
                commit!(Modulator::Noise {
                    period_s,
                    amp: new,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_offset"),
                "Offset",
                offset,
                range.clone(),
                "",
                Some(mid),
                None,
            ) {
                commit!(Modulator::Noise {
                    period_s,
                    amp,
                    offset: new
                });
            }
        }
        Modulator::Bpm {
            divisor,
            amp,
            offset,
        } => {
            let (divisor, amp, offset) = (*divisor, *amp, *offset);
            if let Some(new) = crate::windows::control_panel::bpm_divisor_combo(
                ui,
                &format!("{id}_divisor"),
                divisor,
            ) {
                commit!(Modulator::Bpm {
                    divisor: new,
                    amp,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_amp"),
                "Amp",
                amp,
                0.0..=span,
                "",
                Some(span * 0.5),
                None,
            ) {
                commit!(Modulator::Bpm {
                    divisor,
                    amp: new,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_offset"),
                "Offset",
                offset,
                range.clone(),
                "",
                Some(mid),
                None,
            ) {
                commit!(Modulator::Bpm {
                    divisor,
                    amp,
                    offset: new
                });
            }
        }
        Modulator::Audio {
            band,
            smoothing,
            amp,
            offset,
        } => {
            let (band, smoothing, amp, offset) = (*band, *smoothing, *amp, *offset);
            if let Some(new) = drag_row(
                ui,
                &format!("{id}_band"),
                "Band",
                band as f32,
                0.0..=7.0,
                "",
                Some(0.0),
                None,
            ) {
                let band_u8 = new.round().clamp(0.0, 7.0) as u8;
                commit!(Modulator::Audio {
                    band: band_u8,
                    smoothing,
                    amp,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_amp"),
                "Amp",
                amp,
                0.0..=span,
                "",
                Some(span),
                None,
            ) {
                commit!(Modulator::Audio {
                    band,
                    smoothing,
                    amp: new,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_offset"),
                "Offset",
                offset,
                range.clone(),
                "",
                Some(*range.start()),
                None,
            ) {
                commit!(Modulator::Audio {
                    band,
                    smoothing,
                    amp,
                    offset: new
                });
            }
            ui.weak("audio: needs --features audio at build; reads live FFT bands");
        }
        Modulator::OscBound { addr, .. } => {
            ui.weak(format!("OSC: {addr}"));
        }
        Modulator::MidiBound { cc, channel, .. } => {
            ui.weak(format!("MIDI CC {cc} / Ch {}", *channel + 1));
        }
        // 011-T3.1 — which DJ Link value, and how it maps onto the range.
        Modulator::DjLink {
            source,
            scale,
            offset,
        } => {
            use crate::modulators::djlink::{DeckSel, DeckValue};
            let (source, scale, offset) = (*source, *scale, *offset);
            let choices = [
                DeckValue::Playing(DeckSel::Master),
                DeckValue::Playing(DeckSel::Any),
                DeckValue::OnAir(DeckSel::Master),
                DeckValue::OnAir(DeckSel::Any),
                DeckValue::BeatInBar,
                DeckValue::MasterBpm,
                DeckValue::MasterPitch,
            ];
            ui.horizontal(|ui| {
                ui.set_min_height(theme::ROW_H);
                ui.label(egui::RichText::new("Value").color(theme::TEXT_SECONDARY));
                egui::ComboBox::from_id_salt(format!("{id}_djl_src"))
                    .selected_text(source.label())
                    .show_ui(ui, |ui| {
                        for c in choices {
                            if ui.selectable_label(c == source, c.label()).clicked() && c != source
                            {
                                commit!(Modulator::DjLink {
                                    source: c,
                                    scale,
                                    offset
                                });
                            }
                        }
                    });
            });
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_djl_scale"),
                "Scale",
                scale,
                -span.abs().max(1.0) * 2.0..=span.abs().max(1.0) * 2.0,
                "",
                Some(span),
                None,
            ) {
                commit!(Modulator::DjLink {
                    source,
                    scale: new,
                    offset
                });
            }
            if let Some(new) = slider_row(
                ui,
                &format!("{id}_djl_offset"),
                "Offset",
                offset,
                range.clone(),
                "",
                Some(*range.start()),
                None,
            ) {
                commit!(Modulator::DjLink {
                    source,
                    scale,
                    offset: new
                });
            }
            ui.weak("DJ Link: 0 while off; enable in Show \u{203A} DJ Link");
        }
    }

    new_modulator
}

// ---------------------------------------------------------------------------
// Inline metadata
// ---------------------------------------------------------------------------

/// A small tinted pill of metadata — `Mask · 5`, `U1 ch 301`, `1920×1080`.
/// Carries state, never affordance: chips are not buttons.
pub fn chip(ui: &mut Ui, text: &str, color: egui::Color32) -> egui::Response {
    egui::Frame::new()
        .fill(color.linear_multiply(0.18))
        .inner_margin(egui::Margin::symmetric(6, 1))
        .corner_radius(egui::CornerRadius::same(7))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).small().color(color));
        })
        .response
}

/// A keycap hint — `kbd(ui, "V")`. Same weight as a chip but neutral, so a
/// shortcut never competes with state.
pub fn kbd(ui: &mut Ui, key: &str) -> egui::Response {
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .inner_margin(egui::Margin::symmetric(5, 0))
        .corner_radius(egui::CornerRadius::same(3))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(key)
                    .small()
                    .monospace()
                    .color(theme::TEXT_SECONDARY),
            );
        })
        .response
}

// ---------------------------------------------------------------------------
// Glyphs
// ---------------------------------------------------------------------------
//
// System-font glyphs only — spec §8 rules out an icon font. Each one is
// chosen to be legible at 13 pt in the browser rows and the inspector header.

/// Every non-ASCII glyph `src/ui/**` and `src/windows/**` actually paints
/// (007-T4.3 glyph audit). Kept as flat one-`char` strings, not the sentences
/// they sometimes sit inside — `tests::every_ui_glyph_has_a_font_glyph` walks
/// this list against `egui::FontDefinitions::default()` (as widened by
/// `theme::install`'s `install_fonts`) so a future glyph addition that
/// doesn't render gets caught here instead of in a driven screenshot.
///
/// Excluded on purpose: `keymap.rs::chord_label`'s arrow/`⌫` glyphs — that
/// function only builds `specs/keyboard-accelerators.md` markdown text, never
/// an egui `Label`, so font coverage is irrelevant to it.
#[allow(dead_code)] // consumed by tests::every_ui_glyph_has_a_font_glyph; not by non-test code
pub const UI_GLYPHS: &[&str] = &[
    "\u{A7}",
    "\u{B0}",
    "\u{B7}",
    "\u{D7}",
    "\u{E9}",
    "\u{F7}",
    "\u{2C7}",
    "\u{2013}",
    "\u{2014}",
    "\u{2022}",
    "\u{2026}",
    "\u{203A}",
    "\u{2190}",
    "\u{2191}",
    "\u{2192}",
    "\u{2193}",
    "\u{2194}",
    "\u{21B3}",
    "\u{21E7}",
    "\u{2212}",
    "\u{221E}",
    "\u{2248}",
    "\u{2261}",
    "\u{2265}",
    "\u{229E}",
    "\u{2316}",
    "\u{2318}",
    "\u{2504}",
    "\u{25A0}",
    "\u{25A3}",
    "\u{25A4}",
    "\u{25A6}",
    "\u{25A7}",
    "\u{25A9}",
    "\u{25AA}",
    "\u{25B6}",
    "\u{25B8}",
    "\u{25BE}",
    "\u{25C0}",
    "\u{25C6}",
    "\u{25C7}",
    "\u{25C8}",
    "\u{25C9}",
    "\u{25CB}",
    "\u{25CD}",
    "\u{25CE}",
    "\u{25CF}",
    "\u{25FC}",
    "\u{2600}",
    "\u{2605}",
    "\u{2606}",
    "\u{2669}",
    "\u{266A}",
    "\u{266B}",
    "\u{26A0}",
    "\u{2728}",
    "\u{27F2}",
    "\u{27F3}",
    "\u{1F300}",
    "\u{1F30A}",
    "\u{1F3A8}",
    "\u{1F441}",
    "~",
];

/// Glyph for a layer kind. The operator's first question about a browser row
/// is "what *is* this?" (006 §B2). Shared by every section that lists layers
/// (`ui/browser/layers.rs`, 007-T1.2) so the mapping lives in exactly one
/// place.
pub fn kind_glyph(kind: &LayerKind) -> &'static str {
    match kind {
        LayerKind::Image { .. } => "\u{25A3}",   // ▣ framed square
        LayerKind::Video { .. } => "\u{25B6}",   // ▶
        LayerKind::Svg { .. } => "\u{25C7}",     // ◇ open diamond (007-T4.3: ✦ is tofu)
        LayerKind::FxLayer { .. } => "\u{25C8}", // ◈
        LayerKind::Ndi { .. } => "\u{25CE}",     // ◎
        LayerKind::Pattern { .. } => "\u{25CD}", // ◍ (009-T2.3; in the audited glyph list above)
    }
}

/// Convenience wrapper over [`kind_glyph`] for callers that already have a
/// [`LayerConfig`] in hand.
#[allow(dead_code)] // no caller needs the LayerConfig-based form yet; kept for parity with kind_glyph
pub fn layer_glyph(layer: &LayerConfig) -> &'static str {
    kind_glyph(&layer.kind)
}

/// Glyph for whatever the inspector header is describing.
pub fn selection_glyph(sel: Selection) -> &'static str {
    match sel {
        Selection::None => "\u{229E}",                   // ⊞ the show itself
        Selection::Layer(_) => "\u{25A3}",               // ▣
        Selection::WarpCorner { .. } => "\u{2316}", // ⌖ (007-T4.3: ✣ is tofu; ◆ collides with Content)
        Selection::BezierHandle { .. } => "~",      // ~ (007-T4.3: ∿ is tofu)
        Selection::MaskVertex { .. } => "\u{25C9}", // ◉ (007-T4.3: ⬡ is tofu)
        Selection::MaskGraphVertex { .. } => "\u{25C9}", // ◉
        Selection::EffectNode { .. } => "\u{25C8}", // ◈
        Selection::Cue(_) => "\u{25B8}",            // ▸
        Selection::Output(_) => "\u{25A7}",         // ▧
        Selection::Fixture(_) => "\u{25A4}",        // ▤
        Selection::Universe(_) => "\u{2261}",       // ≡
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- untouched out-of-range values ---------------------------------------

    /// Run one frame of `f` inside a real egui context.
    fn one_frame(mut f: impl FnMut(&mut Ui)) {
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| f(ui));
    }

    /// Regression for the `SetFixturePlacement stale Reverse` crash: a stored
    /// value outside the row's range (274° against −180..180) must not be
    /// clamped and reported as an edit when nobody touched the widget —
    /// that phantom commit became a mutation built from a stage drag's
    /// live, uncommitted placement.
    #[test]
    fn out_of_range_value_is_not_a_phantom_commit() {
        for _ in 0..3 {
            one_frame(|ui| {
                let got = drag_row(
                    ui,
                    "t_rot",
                    "Rotation",
                    274.7,
                    -180.0..=180.0,
                    "",
                    None,
                    None,
                );
                assert_eq!(got, None, "drag_row committed an untouched value");
                let got = slider_row(ui, "t_sl", "Speed", 5.0, 0.0..=2.0, "", Some(1.0), None);
                assert_eq!(got, None, "slider_row committed an untouched value");
            });
        }
    }

    // -- resolve_row_edit ----------------------------------------------------

    #[test]
    fn double_click_resets_to_default() {
        assert_eq!(
            resolve_row_edit(None, None, true, Some(0.5)),
            Some(0.5),
            "double-click commits the default"
        );
    }

    #[test]
    fn double_click_with_no_default_is_a_no_op() {
        assert_eq!(
            resolve_row_edit(Some(0.2), Some(0.9), true, None),
            None,
            "double-click wins over a same-frame release, but there's nothing to reset to"
        );
    }

    #[test]
    fn released_value_commits() {
        assert_eq!(
            resolve_row_edit(None, Some(0.75), false, Some(0.0)),
            Some(0.75)
        );
    }

    #[test]
    fn mid_drag_emits_nothing() {
        assert_eq!(resolve_row_edit(Some(0.3), None, false, Some(0.0)), None);
    }

    #[test]
    fn idle_row_emits_nothing() {
        assert_eq!(resolve_row_edit(None, None, false, Some(0.0)), None);
    }

    #[test]
    fn double_click_beats_a_same_frame_release() {
        // Egui can, in principle, report both in the same frame (double-click
        // that also registers as a drag-stop); reset must win so "reset"
        // never silently becomes "commit whatever the pointer landed on".
        assert_eq!(
            resolve_row_edit(None, Some(0.42), true, Some(1.0)),
            Some(1.0)
        );
    }

    // -- resolve_optional_drag_row ---------------------------------------------

    #[test]
    fn checkbox_ticked_on_seeds_the_override_with_inherited() {
        assert_eq!(
            resolve_optional_drag_row(Some(true), 2.2, None),
            Some(Some(2.2))
        );
    }

    #[test]
    fn checkbox_ticked_off_clears_the_override() {
        assert_eq!(
            resolve_optional_drag_row(Some(false), 2.2, None),
            Some(None)
        );
    }

    #[test]
    fn checkbox_toggle_wins_over_a_same_frame_inner_commit() {
        // Can't happen in practice (the inner widget doesn't exist the frame
        // the checkbox flips), but the precedence should still be the safe
        // one if it ever did — mirrors `resolve_row_edit`'s reset-beats-release.
        assert_eq!(
            resolve_optional_drag_row(Some(true), 2.2, Some(0.9)),
            Some(Some(2.2))
        );
    }

    #[test]
    fn inner_value_commits_while_enabled() {
        assert_eq!(
            resolve_optional_drag_row(None, 2.2, Some(1.4)),
            Some(Some(1.4))
        );
    }

    #[test]
    fn idle_optional_row_emits_nothing() {
        assert_eq!(resolve_optional_drag_row(None, 2.2, None), None);
    }

    // -- format_value ---------------------------------------------------------

    #[test]
    fn px_rounds_to_whole_numbers() {
        assert_eq!(format_value(128.4, "px"), "128 px");
        assert_eq!(format_value(128.6, "px"), "129 px");
    }

    #[test]
    fn percent_rounds_to_whole_numbers() {
        assert_eq!(format_value(49.6, "%"), "50%");
    }

    #[test]
    fn degrees_round_to_whole_numbers() {
        assert_eq!(format_value(90.4, "\u{00B0}"), "90\u{00B0}");
    }

    #[test]
    fn seconds_keep_two_decimals() {
        assert_eq!(format_value(0.25, "s"), "0.25 s");
    }

    #[test]
    fn hz_keeps_one_decimal() {
        assert_eq!(format_value(2.0, "Hz"), "2.0 Hz");
    }

    #[test]
    fn beats_keep_two_decimals() {
        assert_eq!(format_value(0.5, "beats"), "0.50 beats");
    }

    #[test]
    fn unitless_trims_trailing_zeros() {
        assert_eq!(format_value(1.0, ""), "1");
        assert_eq!(format_value(0.5, ""), "0.5");
        assert_eq!(format_value(0.25, ""), "0.25");
    }

    // -- modulator chip glyphs -------------------------------------------------

    #[test]
    fn chip_glyphs_match_the_spec_vocabulary() {
        assert_eq!(modulator_chip_text(&Modulator::Static(0.0)), "\u{00B7}");
        assert_eq!(
            modulator_chip_text(&Modulator::Audio {
                band: 0,
                smoothing: 0.0,
                amp: 1.0,
                offset: 0.0
            }),
            "\u{266A}"
        );
        assert_eq!(
            modulator_chip_text(&Modulator::MidiBound {
                cc: 1,
                channel: 0,
                scale: 1.0,
                offset: 0.0
            }),
            "MIDI"
        );
        assert_eq!(
            modulator_chip_text(&Modulator::OscBound {
                addr: "/x".into(),
                scale: 1.0,
                offset: 0.0
            }),
            "OSC"
        );
        assert_eq!(
            modulator_chip_text(&Modulator::Bpm {
                divisor: 4.0,
                amp: 1.0,
                offset: 0.0
            }),
            "\u{00F7}4"
        );
        assert_eq!(
            modulator_chip_text(&Modulator::Sine {
                period_s: 1.0,
                amp: 1.0,
                phase: 0.0,
                offset: 0.0
            }),
            "~"
        );
    }

    /// Reuses `inspector::bindings::chip_label` — 007-T1.9's note that the
    /// modulator row's hover text should not re-derive that mapping.
    #[test]
    fn chip_hover_text_reuses_bindings_chip_label() {
        let m = Modulator::MidiBound {
            cc: 21,
            channel: 1,
            scale: 1.0,
            offset: 0.0,
        };
        assert_eq!(
            crate::ui::inspector::bindings::chip_label(&m).unwrap(),
            "MIDI CC 21 \u{00B7} ch 1"
        );
        assert!(crate::ui::inspector::bindings::chip_label(&Modulator::Static(0.0)).is_none());
    }

    // -- UI_GLYPHS coverage (007-T4.3) ----------------------------------------

    /// Every glyph `src/ui/**` / `src/windows/**` actually paints must have a
    /// glyph in the font chain rmap installs (`theme::glyph_fallback_definitions`)
    /// — otherwise the operator sees a tofu box, not the icon. This is the
    /// check a driven screenshot can only catch after the fact; this test
    /// catches it at `cargo test` time, for the `Proportional` family every
    /// row/label/button uses unless it opts into `.monospace()`.
    #[test]
    fn every_ui_glyph_has_a_font_glyph() {
        let defs = theme::glyph_fallback_definitions();
        let mut fonts = egui::text::Fonts::new(egui::epaint::text::TextOptions::default(), defs);
        let font_id = egui::FontId::proportional(13.5);
        let mut missing = Vec::new();
        for glyph in UI_GLYPHS {
            for c in glyph.chars() {
                if !fonts.has_glyph(&font_id, c) {
                    missing.push((*glyph, c));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "these UI_GLYPHS entries have no glyph in the installed font chain \
             (tofu on screen): {missing:?} — pick a different glyph or a \
             painter-drawn shape, per the 007-T4.3 glyph audit"
        );
    }
}
