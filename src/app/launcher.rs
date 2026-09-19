//! 007-T4.5f — the **launcher**: first-run window flow, demo picker,
//! projector test session, and the `Launcher → Editing` hand-off.
//!
//! Split out of `app.rs` verbatim (no behaviour change): these nine
//! functions plus `DemoEntry` / `DEMO_LIST` were a contiguous ~770-line
//! block that only `App::resumed` / `App::window_event` call into, and
//! `app.rs` was 8.4k lines. `LauncherState` and `TestSession` stay in
//! `app.rs` — they are `AppState::Launcher`'s payload, so they belong
//! next to the state machine that switches on them.
//!
//! `use super::*` is deliberate: a child module can see its parent's
//! private items, so the move is a cut-and-paste plus visibility
//! markers rather than a re-plumbing of `app.rs`'s (many) private
//! helpers — `init_gpu`, `init_inputs`, `apply_launch_command`,
//! `resolve_project_source` and friends all resolve unchanged.

use super::*;

/// 003-T2.6 — open a temporary windowed `OutputWindow` on the chosen
/// monitor and build the matching `TestPatternRenderer`. Returns
/// `Err(RenderError)` for the operator-visible failure modes
/// (surface init failure, no monitor) so the caller can convert into
/// a `last_error` toast.
pub(super) fn start_test_session(
    event_loop: &ActiveEventLoop,
    gpu: &GpuContext,
    monitor: Option<MonitorHandle>,
) -> std::result::Result<TestSession, RenderError> {
    let output = OutputWindow::new(
        event_loop,
        monitor,
        &gpu.instance,
        &gpu.adapter,
        &gpu.device,
        true, // windowed: true — the spec requires a 1280×720 window
    )?;
    let test_renderer = TestPatternRenderer::new(&gpu.device, output.config.format);
    let sleep_assertion = SleepAssertion::acquire("rmap test pattern");
    Ok(TestSession {
        output,
        test_renderer,
        started_at: std::time::Instant::now(),
        _sleep_assertion: sleep_assertion,
        // P0.7.1 / P0.7.4 — use AlignmentCross so the operator sees the
        // two-projector calibration pattern (centre cross + 25/75%
        // reference ticks + edge frame) rather than the v3 plain
        // crosshair.
        pattern: TestPattern::AlignmentCross,
    })
}

/// 003-T2.6 — render one frame into the test session's surface.
/// Mirrors the editor's render path but stripped to a single
/// `TestPatternRenderer::render` pass on a clear-to-black background.
/// Surface-loss outcomes follow the same recipe as `ControlWindow::render`.
pub(super) fn render_test_session(session: &mut TestSession, gpu: &GpuContext) {
    let frame = match session.output.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            session
                .output
                .surface
                .configure(&gpu.device, &session.output.config);
            return;
        }
        wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
            return;
        }
        wgpu::CurrentSurfaceTexture::Validation => {
            tracing::error!("test session: surface acquire validation error");
            return;
        }
    };
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test session encoder"),
        });
    session
        .test_renderer
        .render(session.pattern, &mut encoder, &view);
    gpu.queue.submit(std::iter::once(encoder.finish()));
    frame.present();
}

/// 003-T2.5 — choose which projector the launcher's dropdown should
/// preselect on first paint. Decision order:
///
/// 1. **Last-used projector**, looked up by stable id (T-003-T2.20
///    will populate `prefs.last_used_projector_uuid`; until then the
///    branch is a no-op for new operators).
/// 2. **Non-primary display** — the typical projector / external
///    display layout.
/// 3. **Display 0** — the always-safe fallback when only one display
///    is attached.
///
/// Returns the index into `monitors` (which mirrors
/// `event_loop.available_monitors()` order). Always in-range.
pub(super) fn default_monitor_for_launcher(
    monitors: &[crate::monitors::MonitorInfo],
    prefs: &prefs::UserPrefs,
    event_loop: &ActiveEventLoop,
) -> usize {
    if monitors.is_empty() {
        return 0;
    }
    if let Some(target_id) = prefs.last_used_projector_uuid.as_deref() {
        if let Some(idx) = monitors
            .iter()
            .position(|m| m.stable_id.as_deref() == Some(target_id))
        {
            return idx;
        }
    }
    let primary = event_loop.primary_monitor();
    if let Some(primary) = primary {
        if let Some(idx) = event_loop.available_monitors().position(|m| m != primary) {
            if idx < monitors.len() {
                return idx;
            }
        }
    }
    0
}

/// 003-T2.2: bring up the launcher window state. Reuses
/// [`init_gpu`] and [`init_inputs`] so the eventual
/// `Launcher → Editing` transition (T-003-T2.3) can move them into
/// `EditingState` without a second wgpu / cpal / midir / rosc
/// init pass.
///
/// The launcher window itself is constructed last because it needs
/// the GPU (for its surface) but does not need a monitor handle —
/// the operator picks the projector inside the launcher (T-003-T2.5).
///
/// Failure here is fatal in the same sense as `init_running_app`'s
/// render-init failure: without a GPU the app has nothing to draw,
/// so the caller routes to `AppState::Failed` and exits.
pub(super) fn init_launcher(event_loop: &ActiveEventLoop) -> Result<LauncherState> {
    let gpu = init_gpu()?;
    let inputs = init_inputs();
    let launcher = crate::windows::launcher::LauncherWindow::new(
        event_loop,
        &gpu.instance,
        &gpu.adapter,
        &gpu.device,
    )?;
    // Kick off the first paint. Without this, winit/macOS may keep
    // the window invisible until the first user-input event triggers
    // a `RedrawRequested` — defeating the launcher's purpose as the
    // first thing the operator sees on a cold start.
    launcher.request_redraw();
    // 003-T2.19 — make sure `~/Documents/rmap/` exists so the launcher
    // and editor's Save-as flow (T2.13) have a default destination.
    // Failures are non-fatal and surfaced as a toast in T-003-T2.4 once
    // the launcher gains its own toast strip; until then we log and
    // carry the warning string for the eventual surface.
    let bootstrap = crate::app::projects_dir::bootstrap();
    if let Some(warning) = bootstrap.warning.as_deref() {
        tracing::warn!(warning, "launcher: projects-dir bootstrap warning");
    }
    // 003-T2.18 + T2.4 — load operator prefs so the launcher can
    // suppress the "Recommended" badge on subsequent launches.
    let prefs = prefs::UserPrefs::load();
    // 003-T2.10 — scan ~/Documents/rmap/ for *.rmap.json files. Falls
    // back to an empty listing if the bootstrap couldn't resolve a
    // path or the directory is unreadable. The launcher's "Open
    // recent" button is disabled while the Vec is empty.
    let recents = bootstrap
        .path
        .as_deref()
        .map(crate::app::recents::scan)
        .unwrap_or_default();
    // 003-T2.5 — enumerate monitors once on mount; the per-frame
    // refresh in launcher_render keeps the dropdown live across
    // hot-plug.
    let monitors = crate::monitors::list(event_loop);
    let selected_monitor = default_monitor_for_launcher(&monitors, &prefs, event_loop);
    Ok(LauncherState {
        launcher,
        gpu,
        inputs,
        projects_bootstrap: bootstrap,
        prefs,
        recents,
        monitors,
        selected_monitor,
        selected_secondary_monitor: None,
        test_session: None,
        last_error: None,
        demo_thumbnails: HashMap::new(),
    })
}

/// 007-T4.2 — one entry in the launcher's Demos card.
pub(super) struct DemoEntry {
    slug: &'static str,
    title: &'static str,
    /// One-line description shown under the title (spec: "each with a
    /// one-line description and a 96×54 thumbnail").
    description: &'static str,
    /// JPEG bytes for the 96×54 thumbnail, embedded at compile time from
    /// `assets/demos/thumbs/` (generated by `examples/gen_demo_photo.rs`).
    thumb_jpeg: &'static [u8],
}

/// 007-T4.2 — the five bundled demos. Extending this list is the entire
/// cost of adding a demo to the launcher (plus the `.rmap.json` + media
/// under `assets/demos/`, and its thumbnail from `gen_demo_photo.rs`).
pub(super) const DEMO_LIST: &[DemoEntry] = &[
    DemoEntry {
        slug: "window-glow",
        title: "Window Glow",
        description: "One warped photo layer — the smallest possible show.",
        thumb_jpeg: include_bytes!("../../assets/demos/thumbs/window-glow.jpg"),
    },
    DemoEntry {
        slug: "film-strip",
        title: "Film Strip",
        description: "Four photo layers composited into a 2×2 collage.",
        thumb_jpeg: include_bytes!("../../assets/demos/thumbs/film-strip.jpg"),
    },
    DemoEntry {
        slug: "test-grid",
        title: "Test Grid",
        description: "SVG registration grid for projector alignment.",
        thumb_jpeg: include_bytes!("../../assets/demos/thumbs/test-grid.jpg"),
    },
    DemoEntry {
        slug: "fx-ripple-wash",
        title: "Ripple Wash",
        description: "A procedural FX layer: a mask-edge ripple wash.",
        thumb_jpeg: include_bytes!("../../assets/demos/thumbs/fx-ripple-wash.jpg"),
    },
    DemoEntry {
        slug: "led-wall",
        title: "LED Wall",
        description: "Two Art-Net strips + a 16×16 panel framing a photo.",
        thumb_jpeg: include_bytes!("../../assets/demos/thumbs/led-wall.jpg"),
    },
];

/// 007-T4.2 — decode one demo thumbnail (bundled via `include_bytes!` in
/// [`DEMO_LIST`]) and register it as an egui texture. `demo_thumbnails`
/// caches the result so this only runs once per slug per process.
///
/// Panics on a decode failure: these bytes are checked-in output from
/// `examples/gen_demo_photo.rs`, so a failure here means the asset
/// itself is corrupt, not anything the operator did — the same
/// "programmer error, not runtime condition" class as a missing font.
pub(super) fn load_demo_thumbnail(ctx: &egui::Context, demo: &DemoEntry) -> egui::TextureHandle {
    let decoded = image::load_from_memory(demo.thumb_jpeg)
        .unwrap_or_else(|e| panic!("demo thumbnail {} failed to decode: {e}", demo.slug))
        .to_rgba8();
    let (w, h) = decoded.dimensions();
    let color_image =
        egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], decoded.as_raw());
    ctx.load_texture(
        format!("demo_thumb_{}", demo.slug),
        color_image,
        egui::TextureOptions::LINEAR,
    )
}

/// 003-T2.2: render one launcher frame with the placeholder body.
/// Returns the [`LauncherAction`] (if any) the operator triggered
/// during the frame — `T-003-T2.4` populates the variant from the
/// three start-button click handlers; today's placeholder body
/// simply leaves it `None`.
///
/// Extracted so the window-event arm stays focused on event
/// dispatch; the closure passed to `LauncherWindow::render` captures
/// `&mut action` so the click handlers can write into it without
/// threading the value through the egui callback's return type.
pub(super) fn launcher_render(
    state: &mut LauncherState,
    event_loop: &ActiveEventLoop,
) -> Option<LauncherAction> {
    use crate::controls::ProjectSource;

    // 003-T2.5 — refresh the cached monitor list every frame so a
    // hot-plug surfaces in the dropdown within one paint. Cheap (the
    // enumeration is a small Vec<MonitorInfo> over a handful of
    // displays). Clamp `selected_monitor` against the new length so
    // unplugging the previously-selected display falls back gracefully.
    state.monitors = crate::monitors::list(event_loop);
    if state.selected_monitor >= state.monitors.len() {
        state.selected_monitor =
            default_monitor_for_launcher(&state.monitors, &state.prefs, event_loop);
    }
    // Clamp the Follow slot the same way: a hot-unplug of the secondary
    // display, or the Lead being changed to what was previously the
    // Follow, clears the slot rather than leaving it pointing at a
    // stale / duplicate index.
    if let Some(sec) = state.selected_secondary_monitor {
        if sec >= state.monitors.len() || sec == state.selected_monitor {
            state.selected_secondary_monitor = None;
        }
    }

    // 003-T2.6 — drop the last_error if it's expired so the closure's
    // banner test (read after this) sees a fresh state.
    let now_inst = std::time::Instant::now();
    if let Some((_, expires_at)) = state.last_error.as_ref() {
        if now_inst >= *expires_at {
            state.last_error = None;
        }
    }

    // Split-borrow against the LauncherState fields the egui closure
    // needs to read alongside the &mut self.launcher.render call. Rust's
    // borrow checker tracks disjoint fields, so this is safe — the
    // closure only touches each field via its dedicated reference,
    // never via `state` directly.
    let device = &state.gpu.device;
    let queue = &state.gpu.queue;
    let prefs = &state.prefs;
    let recents = &state.recents;
    let monitors = &state.monitors;
    let selected_monitor = &mut state.selected_monitor;
    let selected_secondary_monitor = &mut state.selected_secondary_monitor;
    let test_session_active = state.test_session.is_some();
    let demo_thumbnails = &mut state.demo_thumbnails;
    // P0.7.1 — request to identify a specific monitor (flash the alignment
    // cross on it for 5 s via the existing TestSession). `None` when no
    // request this frame; `Some(idx)` when the operator clicked an
    // identify button.
    let mut identify_request: Option<usize> = None;
    let last_error_label = state.last_error.as_ref();
    let mut action: Option<LauncherAction> = None;
    // Snapshot `now` once outside the closure so each entry's relative
    // date reads consistently within a single frame.
    let now = std::time::SystemTime::now();

    let render_result = state.launcher.render(device, queue, |ui| {
        egui::CentralPanel::default().show_inside(ui, |panel_ui| {
            // PCleanup.7.x-fix — wrap the launcher content in a vertical
            // ScrollArea so an operator who drags the resizable window
            // shorter than the natural content stack (heading + 5 buttons
            // + demos + projector picker, ~640 px tall) can scroll instead
            // of seeing the bottom of the stack clipped off-screen.
            egui::ScrollArea::vertical()
                .id_salt("launcher_central_scroll")
                .auto_shrink([false, false])
                .show(panel_ui, |panel_ui| {
                    panel_ui.add_space(theme::SP_4);
                    panel_ui.vertical_centered(|center_ui| {
                        center_ui.heading("rmap");
                        center_ui.add_space(4.0);
                        center_ui.weak("Projection mapping for live shows.");
                    });
                    panel_ui.add_space(theme::SP_4);

                    // 007-T4.2 — three parallel cards: Recent shows · New
                    // show · Demos. Replaces the old vertical five-button
                    // stack (006 §B10: "Launcher ... asks 'what picture?'"
                    // with no sense of the three actually-different starting
                    // points an operator has). Spec §11 acceptance #1 wants
                    // a first launch that reads at a glance; three cards
                    // side by side read faster than five stacked buttons.
                    panel_ui.columns(3, |cols| {
                        // ---- Recent shows ---------------------------------
                        theme::section_frame().show(&mut cols[0], |ui| {
                            ui.label(
                                egui::RichText::new("Recent shows")
                                    .color(theme::ACCENT)
                                    .strong(),
                            );
                            ui.add_space(theme::SP_2);
                            if recents.is_empty() {
                                ui.weak("No recent shows yet — try a demo below.");
                            } else {
                                egui::ScrollArea::vertical()
                                    .id_salt("launcher_recents_scroll")
                                    .max_height(260.0)
                                    .show(ui, |ui| {
                                        for entry in recents.iter() {
                                            let date = crate::app::recents::relative_date(
                                                entry.modified,
                                                now,
                                            );
                                            let label = egui::RichText::new(format!(
                                                "{}\n{date}",
                                                entry.label
                                            ));
                                            let width = ui.available_width();
                                            if ui
                                                .add_sized(
                                                    egui::vec2(width, 40.0),
                                                    egui::Button::new(label),
                                                )
                                                .clicked()
                                            {
                                                action = Some(LauncherAction::Launch {
                                                    project: ProjectSource::RecentPath(
                                                        entry.path.clone(),
                                                    ),
                                                    monitor: *selected_monitor,
                                                    secondary_monitor: *selected_secondary_monitor,
                                                    windowed: true,
                                                });
                                            }
                                            ui.add_space(theme::SP_1);
                                        }
                                    });
                            }
                        });

                        // ---- New show --------------------------------------
                        theme::section_frame().show(&mut cols[1], |ui| {
                            ui.label(
                                egui::RichText::new("New show")
                                    .color(theme::ACCENT)
                                    .strong(),
                            );
                            ui.add_space(theme::SP_2);
                            let width = ui.available_width();
                            if ui
                                .add_sized(
                                    egui::vec2(width, 44.0),
                                    egui::Button::new("Start a new show"),
                                )
                                .clicked()
                            {
                                action = Some(LauncherAction::Launch {
                                    project: ProjectSource::Empty,
                                    monitor: *selected_monitor,
                                    secondary_monitor: *selected_secondary_monitor,
                                    windowed: true,
                                });
                            }
                            ui.add_space(theme::SP_2);
                            // Spec §3 "Rig-first framing" — a new operator's
                            // first question should be "what am I driving?"
                            // (006 §B10), not "what picture?". The empty
                            // project still opens on the Layer/Build canvas
                            // (007-T4.2 doesn't change the launch path), but
                            // the hint points at Rig mode immediately.
                            ui.weak(
                                "Start with your outputs: add strips and \
                                 panels in Rig mode (R).",
                            );
                        });

                        // ---- Demos ------------------------------------------
                        theme::section_frame().show(&mut cols[2], |ui| {
                            ui.label(egui::RichText::new("Demos").color(theme::ACCENT).strong());
                            ui.add_space(theme::SP_2);
                            let badge = !prefs.first_launch_completed;
                            egui::ScrollArea::vertical()
                                .id_salt("launcher_demos_scroll")
                                .max_height(340.0)
                                .show(ui, |ui| {
                                    for (idx, demo) in DEMO_LIST.iter().enumerate() {
                                        let texture = demo_thumbnails
                                            .entry(demo.slug)
                                            .or_insert_with(|| load_demo_thumbnail(ui.ctx(), demo))
                                            .clone();
                                        let row = ui.horizontal(|ui| {
                                            ui.add(egui::Image::from_texture((
                                                texture.id(),
                                                egui::vec2(64.0, 36.0),
                                            )));
                                            ui.vertical(|ui| {
                                                let title = if idx == 0 && badge {
                                                    egui::RichText::new(format!("★ {}", demo.title))
                                                        .strong()
                                                } else {
                                                    egui::RichText::new(demo.title).strong()
                                                };
                                                ui.label(title);
                                                ui.weak(demo.description);
                                            });
                                        });
                                        let click = ui.interact(
                                            row.response.rect,
                                            ui.id().with(("launcher_demo", demo.slug)),
                                            egui::Sense::click(),
                                        );
                                        if click.hovered() {
                                            ui.painter().rect_stroke(
                                                click.rect,
                                                egui::CornerRadius::same(4),
                                                egui::Stroke::new(1.0, theme::ACCENT_DIM),
                                                egui::StrokeKind::Outside,
                                            );
                                        }
                                        if click.clicked() {
                                            // 003-T2.9 — telemetry: demo button click.
                                            tracing::info!(
                                                target: "rmap::ux",
                                                event = "demo_clicked",
                                                demo = demo.slug,
                                            );
                                            action = Some(LauncherAction::Launch {
                                                project: ProjectSource::Demo(demo.slug),
                                                monitor: *selected_monitor,
                                                secondary_monitor: *selected_secondary_monitor,
                                                windowed: true,
                                            });
                                        }
                                        ui.add_space(theme::SP_2);
                                        ui.separator();
                                        ui.add_space(theme::SP_1);
                                    }
                                });
                        });
                    });
                    panel_ui.add_space(theme::SP_4);

                    panel_ui.vertical_centered(|center_ui| {
                        // Projector picker. Two named slots: Lead (required,
                        // the display Go Live fullscreens by default) and
                        // Follow (optional, the second display for edge-blend
                        // or cueing). Each slot has an Identify button that
                        // flashes the alignment cross on its display for 5 s.
                        center_ui.add_space(20.0);
                        if monitors.is_empty() {
                            center_ui.weak("No displays detected");
                        } else if monitors.len() == 1 {
                            center_ui.horizontal(|row| {
                                row.label(format!("Projector: {}", monitors[0].name));
                                let identify_label = if test_session_active {
                                    "Identifying…"
                                } else {
                                    "Identify"
                                };
                                if row
                                    .add_enabled(
                                        !test_session_active,
                                        egui::Button::new(identify_label),
                                    )
                                    .clicked()
                                {
                                    identify_request = Some(0);
                                }
                            });
                        } else {
                            center_ui.label("Projectors");
                            center_ui.weak(
                                "Lead is the projector your show goes live on. \
                                 Follow is an optional second projector.",
                            );
                            // v1 caps at two projectors; the slot UI enforces
                            // it structurally, this line just explains why.
                            if monitors.len() >= 3 {
                                center_ui.weak(
                                    "v1 supports up to 2 projectors. \
                                     3+ projectors and per-edge configuration \
                                     are planned for a future phase \
                                     — see specs/roadmap.md.",
                                );
                            }

                            // Lead slot.
                            let lead_name = monitors[*selected_monitor].name.clone();
                            center_ui.horizontal(|row| {
                                row.label("Lead");
                                egui::ComboBox::from_id_salt("launcher_lead_monitor")
                                    .selected_text(lead_name)
                                    .show_ui(row, |ui| {
                                        for (idx, m) in monitors.iter().enumerate() {
                                            let resp =
                                                ui.selectable_value(selected_monitor, idx, &m.name);
                                            // Promoting the current Follow to
                                            // Lead clears Follow so the same
                                            // display isn't claimed twice.
                                            if resp.changed()
                                                && *selected_secondary_monitor == Some(idx)
                                            {
                                                *selected_secondary_monitor = None;
                                            }
                                        }
                                    });
                                let lead_idx = *selected_monitor;
                                let identify_label =
                                    if test_session_active && identify_request == Some(lead_idx) {
                                        "Identifying…"
                                    } else {
                                        "Identify"
                                    };
                                if row
                                    .add_enabled(
                                        !test_session_active,
                                        egui::Button::new(identify_label),
                                    )
                                    .clicked()
                                {
                                    identify_request = Some(lead_idx);
                                }
                            });

                            // Follow slot.
                            let follow_name: String = match *selected_secondary_monitor {
                                Some(idx) => monitors[idx].name.clone(),
                                None => "— None —".to_string(),
                            };
                            center_ui.horizontal(|row| {
                                row.label("Follow");
                                egui::ComboBox::from_id_salt("launcher_follow_monitor")
                                    .selected_text(follow_name)
                                    .show_ui(row, |ui| {
                                        ui.selectable_value(
                                            selected_secondary_monitor,
                                            None,
                                            "— None —",
                                        );
                                        for (idx, m) in monitors.iter().enumerate() {
                                            if idx == *selected_monitor {
                                                continue;
                                            }
                                            ui.selectable_value(
                                                selected_secondary_monitor,
                                                Some(idx),
                                                &m.name,
                                            );
                                        }
                                    });
                                if let Some(sec_idx) = *selected_secondary_monitor {
                                    let identify_label = if test_session_active
                                        && identify_request == Some(sec_idx)
                                    {
                                        "Identifying…"
                                    } else {
                                        "Identify"
                                    };
                                    if row
                                        .add_enabled(
                                            !test_session_active,
                                            egui::Button::new(identify_label),
                                        )
                                        .clicked()
                                    {
                                        identify_request = Some(sec_idx);
                                    }
                                    if row.button("Clear").clicked() {
                                        *selected_secondary_monitor = None;
                                    }
                                } else {
                                    row.weak("(optional)");
                                }
                            });
                        }

                        // 003-T2.6 — error banner. Renders below the dropdown
                        // when the most-recent failure is still within its TTL.
                        if let Some((msg, _)) = last_error_label {
                            center_ui.add_space(10.0);
                            center_ui.colored_label(theme::DESTRUCTIVE, msg.as_str());
                        }
                    });
                }); // close ScrollArea (PCleanup.7.x-fix)
        });
    });
    if let Err(err) = render_result {
        tracing::error!(?err, "launcher render frame failed");
    }

    // 003-T2.6 / P0.7.1 — open the test session if a Test or
    // Identify button was clicked this frame. Done after the render
    // closure returns so we don't hold the egui borrow while
    // creating a sibling winit Window.
    //
    // Identify (P0.7.1) overrides `state.selected_monitor` to the
    // specific row clicked, then runs the same launch_test_session
    // path — the test session uses `state.selected_monitor` as the
    // target. Identify uses `TestPattern::AlignmentCross` (added by
    // P0.7.4) rather than the v3 `Crosshair` so operators see the
    // calibration pattern they need for the two-projector workflow.
    if let Some(idx) = identify_request {
        state.selected_monitor = idx;
        launch_test_session(state, event_loop);
    }

    action
}

/// 003-T2.6 — pump the test session: tear it down once 5s have
/// elapsed, otherwise request another redraw. Called from
/// `about_to_wait` so the temporary output window keeps painting
/// even though the launcher's `ControlFlow::Wait` would otherwise
/// suppress redraws.
pub(super) fn pump_test_session(state: &mut LauncherState) {
    let Some(session) = state.test_session.as_ref() else {
        return;
    };
    if session.started_at.elapsed() >= TEST_SESSION_DURATION {
        tracing::info!("test pattern session expired; closing window");
        state.test_session = None;
        return;
    }
    session.output.window.request_redraw();
}

/// 003-T2.6 — try to open a test session in response to a button
/// click. Failures (surface init, no monitor reported) flow through
/// `last_error` so the launcher renders a small red banner.
pub(super) fn launch_test_session(state: &mut LauncherState, event_loop: &ActiveEventLoop) {
    if state.test_session.is_some() {
        return;
    }
    let monitor = event_loop.available_monitors().nth(state.selected_monitor);
    match start_test_session(event_loop, &state.gpu, monitor) {
        Ok(session) => {
            tracing::info!(
                target: "rmap::ux",
                event = "test_pattern_started",
                monitor = state.selected_monitor,
            );
            session.output.window.request_redraw();
            state.test_session = Some(session);
        }
        Err(err) => {
            tracing::error!(?err, "couldn't open test pattern surface");
            state.last_error = Some((
                format!("Couldn't open the test pattern: {err}"),
                std::time::Instant::now() + LAUNCHER_ERROR_TTL,
            ));
        }
    }
}

/// 003-T2.2: dispatch a winit window event to the launcher window.
/// Mirrors `handle_editing_window_event` but for the much smaller
/// launcher state (no project, no render graph, no keyboard chord
/// handling).
///
/// Returns `Some(LauncherAction)` when the operator clicked a start
/// button this frame (T-003-T2.4 populates the launcher_render
/// closure to do that); `None` otherwise. The caller — `App::window_event` —
/// owns the move-out of `LauncherState` and the `AppState` swap, so
/// the action is bubbled up rather than acted on here.
pub(super) fn handle_launcher_window_event(
    state: &mut LauncherState,
    event_loop: &ActiveEventLoop,
    window_id: WindowId,
    event: WindowEvent,
) -> Option<LauncherAction> {
    // 003-T2.6 — events for the temporary test-pattern output window.
    // CloseRequested closes the test session without exiting the app;
    // Resized reconfigures the test surface; RedrawRequested paints
    // one frame of the test pattern.
    if let Some(session) = state.test_session.as_mut() {
        if session.output.window.id() == window_id {
            match event {
                WindowEvent::CloseRequested => {
                    state.test_session = None;
                }
                WindowEvent::Resized(new_size) => {
                    let cfg = &mut session.output.config;
                    cfg.width = new_size.width.max(1);
                    cfg.height = new_size.height.max(1);
                    session.output.surface.configure(&state.gpu.device, cfg);
                }
                WindowEvent::RedrawRequested => {
                    render_test_session(session, &state.gpu);
                }
                _ => {}
            }
            return None;
        }
    }

    if window_id != state.launcher.id() {
        return None;
    }
    let resp = state.launcher.on_window_event(&event);
    match event {
        WindowEvent::CloseRequested => {
            event_loop.exit();
            None
        }
        WindowEvent::Resized(new_size) => {
            state.launcher.resize(&state.gpu.device, new_size);
            state.launcher.request_redraw();
            None
        }
        WindowEvent::RedrawRequested => launcher_render(state, event_loop),
        _ => {
            if resp.repaint {
                state.launcher.request_redraw();
            }
            None
        }
    }
}
