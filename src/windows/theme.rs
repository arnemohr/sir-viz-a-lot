//! Central egui theme tokens and theme hook for rmap's windows.
//!
//! Both the control window (`windows::control`) and the launcher window
//! (`windows::launcher`) call [`install`] on their `egui::Context` after
//! creation so any future style change — colours, spacing, fonts,
//! pixels-per-point, dark/light mode — lives in **one place** instead of
//! drifting across two `Context::default()` call sites.
//!
//! # Colour system
//!
//! One warm accent (gold), low-saturation panel backgrounds, secondary
//! text grey, distinct warning/destructive/success semantics.  WCAG AA
//! contrast: `TEXT_PRIMARY` (220, 220, 220) on `BG_PANEL` (20, 22, 28)
//! is approximately 10:1 — well above the 4.5:1 minimum.
//!
//! ## Colour constants
//!
//! Constants are `pub` so every paint path may import them.

// ── Background hierarchy ────────────────────────────────────────────────────
//
// Three steps so the operator's eye reads the panel structure at a glance:
//   BG_DEEP    — main app background; far behind everything
//   BG_PANEL   — side panels, top bar, the dominant "chrome" surface
//   BG_RAISED  — inputs / buttons; lifted off the panel so they look hittable
//
// Cool neutral greys (warmer than pure-grey, cooler than slate) so the gold
// accent reads as the only warm note in the UI.

pub const BG_DEEP: egui::Color32 = egui::Color32::from_rgb(10, 11, 14);
/// Backwards-compat alias for BG_DEEP (was the v0.4 name).
pub const BG_BACKGROUND: egui::Color32 = BG_DEEP;
pub const BG_PANEL: egui::Color32 = egui::Color32::from_rgb(22, 24, 30);
/// Raised surfaces — buttons, inputs, combobox heads. Slightly lighter
/// than `BG_PANEL` so a button on a panel reads as separable without a
/// stroke. Hover / active states bump this further.
pub const BG_RAISED: egui::Color32 = egui::Color32::from_rgb(32, 35, 42);

// ── Text hierarchy ──────────────────────────────────────────────────────────
//
// Three steps so labels never compete with values:
//   TEXT_PRIMARY    — values + headlines; full contrast
//   TEXT_SECONDARY  — labels next to values; ~70% contrast
//   TEXT_TERTIARY   — hints, file paths, empty-state copy; ~50% contrast
//
// All three meet WCAG AA against BG_PANEL.

pub const TEXT_PRIMARY: egui::Color32 = egui::Color32::from_rgb(228, 230, 235);
pub const TEXT_SECONDARY: egui::Color32 = egui::Color32::from_rgb(160, 165, 175);
#[allow(dead_code)] // surfacing tertiary-tier hints lands incrementally
pub const TEXT_TERTIARY: egui::Color32 = egui::Color32::from_rgb(110, 115, 125);

/// Subtle dividing stroke between sections — cool grey at ~25% panel luminance.
#[allow(dead_code)] // ditto — incremental adoption as section dividers ship.
pub const BORDER: egui::Color32 = egui::Color32::from_rgb(46, 50, 60);

// ── Accent ───────────────────────────────────────────────────────────────────

/// Warm gold — the primary interactive accent. Softened from the v0.4
/// (255, 200, 100) so it reads as a designer choice rather than a hot
/// highlight, while keeping plenty of contrast against the cool panel
/// backgrounds.
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(235, 190, 110);
/// Dimmed warm gold — used for unselected handles and secondary accent hits.
pub const ACCENT_DIM: egui::Color32 = egui::Color32::from_rgb(175, 140, 75);

// ── Semantic status ───────────────────────────────────────────────────────────

#[allow(dead_code)] // reserved for forthcoming warning-toast surfaces
pub const WARNING: egui::Color32 = egui::Color32::from_rgb(255, 180, 80);
pub const DESTRUCTIVE: egui::Color32 = egui::Color32::from_rgb(220, 100, 100);
pub const SUCCESS: egui::Color32 = egui::Color32::from_rgb(120, 200, 140);

// ── Canvas interaction handles ────────────────────────────────────────────────

/// Unselected warp handle / mask vertex / drag-source marker.
pub const HANDLE_DEFAULT: egui::Color32 = ACCENT_DIM;
/// Selected / active warp handle / mask vertex.
pub const HANDLE_ACTIVE: egui::Color32 = ACCENT;

// ── Canvas overlays ───────────────────────────────────────────────────────────

/// Warp mesh grid lines — faint cool-tinted stroke.
pub const MESH_LINE: egui::Color32 = egui::Color32::from_rgba_premultiplied(160, 200, 255, 90);
/// Selected-layer outline — warm accent so it reads as "mine".
#[allow(dead_code)] // reserved for the M4 selected-layer outline (UX punch-list item)
pub const SELECTED_OUTLINE: egui::Color32 = ACCENT;
/// Mask polygon edge — violet so it's distinct from both the accent and
/// the neutral layer-outline palette.
pub const MASK_EDGE: egui::Color32 = egui::Color32::from_rgb(140, 100, 200);
/// Dark outline stroke drawn behind unselected handle dots so they pop
/// against any canvas content colour.
pub const HANDLE_OUTLINE: egui::Color32 = egui::Color32::from_gray(40);

// ── 007-T1.4 ─────────────────────────────────────────────────────────────────
//
// The 8-entry per-layer `LAYER_PALETTE` that used to colour layer bounding-box
// outlines (`scene_editor::layer_color`) is gone: §8's "accent = selection
// only" replaced it with selected-in-`ACCENT` / everything-else-ghosted (see
// `scene_editor::paint_layer_outlines`). `render::overlay::layer_color` — a
// different, GPU-side outline pass unrelated to this egui stage — keeps its
// own literal copy of the old palette values; it is out of scope here.

// ── 007 §8 — spacing scale + semantic colours ────────────────────────────────
//
// One scale, four steps. Every gap in `src/ui/` is one of these; ad-hoc
// `add_space(7.0)` is how the v3 panels drifted into looking hand-stacked.

/// 4 px — inside a row, between a glyph and its label.
pub const SP_1: f32 = 4.0;
/// 8 px — between rows inside a section card.
pub const SP_2: f32 = 8.0;
/// 12 px — a section card's inner margin.
pub const SP_3: f32 = 12.0;
/// 16 px — between section cards, and panel edge insets.
pub const SP_4: f32 = 16.0;

/// Standard control-row height (spec §8: "row height 26").
pub const ROW_H: f32 = 26.0;

/// Warp mesh / bezier geometry — **blue** per the §8 meaning rules
/// (accent = selection only; blue = mesh; violet = mask).
/// The translucent grid-line variant stays [`MESH_LINE`].
pub const MESH: egui::Color32 = egui::Color32::from_rgb(110, 180, 255);

/// Mask geometry — **violet**. Alias of the pre-007 [`MASK_EDGE`] so both
/// names resolve to one colour while call sites migrate.
pub const MASK: egui::Color32 = MASK_EDGE;

/// Live / OK — **green**. Alias of [`SUCCESS`], named for what it means on
/// the stage and in the cue list ("this is what the projector shows now").
pub const LIVE: egui::Color32 = SUCCESS;

/// 007-T1.4 — alpha applied to stage geometry that exists but isn't the
/// current selection (spec §3.2: "the rest at 25% alpha"). Multiplied onto
/// whatever colour the geometry would otherwise use — a ghosted mask stays
/// recognisably violet, a ghosted outline stays neutral — so the mode's §8
/// colour meaning still reads at a glance, just muted enough that the
/// selected object is unambiguous.
pub const GHOST_ALPHA: f32 = 0.25;

/// Frame for one inspector / browser **section card**: `BG_DEEP` inset on
/// `BG_PANEL`, per §8. Used by `ui::primitives::section_card`.
pub fn section_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_DEEP)
        .inner_margin(egui::Margin::symmetric(SP_3 as i8, SP_2 as i8))
        .corner_radius(egui::CornerRadius::same(4))
}

// ── Fonts (007-T4.3 glyph audit) ─────────────────────────────────────────────
//
// egui's default `Proportional` family only falls back to the emoji fonts
// (`NotoEmoji-Regular`, `emoji-icon-font`) after `Ubuntu-Light`, so a large
// slice of the plain geometric/dingbat glyphs `src/ui/**` uses for kind and
// selection icons — box-drawing arrows, `⌫`, `≡`, `▸`, `▾`, `◈`, `●`, … —
// render as tofu even though the *bundled* `Hack` monospace font already
// covers them (it's egui's `Monospace` family's primary font today). This is
// not "an icon font" in the sense spec §8 rules out — no new asset is added —
// it is widening the fallback chain of a font already shipped in the binary
// so the same glyph renders the same whether a label happens to be
// proportional or monospace. `primitives::UI_GLYPHS`'s test asserts the
// glyphs actually in use render after this fallback is installed; anything
// that still doesn't (checked against `egui::FontDefinitions::default()`
// with this fallback, in that test) gets a different glyph or a word instead,
// not left to chance.
/// The `FontDefinitions` rmap actually paints with: egui's defaults, with
/// `Hack` widened into the `Proportional` family's fallback chain. Exposed
/// (not just called from [`install`]) so
/// `primitives::tests::every_ui_glyph_has_a_font_glyph` checks glyph coverage
/// against the *real* fallback chain instead of a second copy of it that
/// could silently drift from what the app actually installs.
pub(crate) fn glyph_fallback_definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(chain) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        if let Some(pos) = chain.iter().position(|name| name == "Ubuntu-Light") {
            chain.insert(pos + 1, "Hack".to_owned());
        } else {
            chain.push("Hack".to_owned());
        }
    }
    fonts
}

fn install_fonts(ctx: &egui::Context) {
    ctx.set_fonts(glyph_fallback_definitions());
}

// ── Theme hook ────────────────────────────────────────────────────────────────

/// Apply rmap's egui theme to `ctx`. Call once, immediately after
/// `egui::Context::default()`.
///
/// Overrides egui's built-in dark `Visuals` with rmap's colour tokens so
/// every panel, window, and widget inherits the palette without per-widget
/// colour overrides. Also installs rmap's spacing + typography overrides
/// — the v0.5 pass loosened item spacing and bumped button padding so
/// the control-window panels stop feeling cramped under the dense
/// Treatment / Effect-chain rows.
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);

    let mut style: egui::Style = (*ctx.global_style()).clone();

    // ── Visuals ────────────────────────────────────────────────────────
    let mut visuals = egui::Visuals::dark();

    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_PANEL;
    visuals.extreme_bg_color = BG_DEEP;

    // Override the text colour for non-interactive widgets (labels, etc.).
    visuals.override_text_color = Some(TEXT_PRIMARY);

    // Selection highlight — translucent accent.
    visuals.selection.bg_fill = ACCENT.linear_multiply(0.35);
    visuals.selection.stroke = egui::Stroke::new(1.0, ACCENT);

    // Widget fill colours layered above BG_PANEL: inactive lifts off the
    // panel surface; hover + active brighten further so the operator
    // gets unmistakable pointer feedback without colour-flashing.
    let widget_bg = BG_RAISED;
    let widget_bg_hovered = egui::Color32::from_rgb(44, 48, 58);
    let widget_bg_active = egui::Color32::from_rgb(56, 62, 76);

    visuals.widgets.inactive.weak_bg_fill = widget_bg;
    visuals.widgets.inactive.bg_fill = widget_bg;

    visuals.widgets.hovered.weak_bg_fill = widget_bg_hovered;
    visuals.widgets.hovered.bg_fill = widget_bg_hovered;
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.active.weak_bg_fill = widget_bg_active;
    visuals.widgets.active.bg_fill = widget_bg_active;
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.5, ACCENT);

    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, BORDER);

    // Slightly more rounded widget corners — 4 px (egui default is 2)
    // reads as modern without straying into "macOS-glassy" territory.
    let r4 = egui::CornerRadius::same(4);
    visuals.widgets.noninteractive.corner_radius = r4;
    visuals.widgets.inactive.corner_radius = r4;
    visuals.widgets.hovered.corner_radius = r4;
    visuals.widgets.active.corner_radius = r4;
    visuals.widgets.open.corner_radius = r4;
    visuals.window_corner_radius = egui::CornerRadius::same(6);
    visuals.menu_corner_radius = egui::CornerRadius::same(6);

    // Hyperlink colour.
    visuals.hyperlink_color = ACCENT;

    style.visuals = visuals;

    // ── Spacing ────────────────────────────────────────────────────────
    // egui defaults pack rows tightly (item_spacing.y = 3) which makes
    // the dense Advanced / Treatment panels read as a wall of text. Two
    // changes have outsized impact:
    //
    //   item_spacing.y  3 →  6   (twice the breathing room between rows)
    //   button_padding (4,1) → (10,5)  (visible padding inside buttons)
    //
    // Indent stays at the egui default (18) so collapsing-header content
    // remains aligned with its peers. interact_size.y bumps from 18 → 22
    // so sliders and dropdowns have a comfortable click target.
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 22.0;
    // Slightly larger gaps around panel + menu chrome so floating
    // surfaces don't feel pinned to the edge.
    style.spacing.window_margin = egui::Margin::same(10);
    style.spacing.menu_margin = egui::Margin::same(8);

    // ── Typography ─────────────────────────────────────────────────────
    // Bump heading + button up from egui defaults so section titles
    // (CollapsingHeader labels) and primary buttons read as distinct
    // tiers. Body stays at 14 — the dense slider / combobox rows are
    // already tightly packed; making them larger would force us to
    // re-think the row layouts.
    use egui::{FontFamily, FontId, TextStyle};
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(17.0, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(13.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(13.0, FontFamily::Monospace),
    );

    ctx.set_global_style(style);
}
