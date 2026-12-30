//! Wayland `zwlr_layer_shell_v1` + COSMIC `zcosmic_toplevel_info_v1` / `zcosmic_toplevel_manager_v1` + `calloop` compositor runtime.
use crate::app::App;
use crate::guard;
use crate::jobs;
use crate::layout::STRIP;
use crate::xkb::Xkb;
use calloop::ping::make_ping;
use calloop::timer::{TimeoutAction, Timer};
use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use cosmic_protocols::toplevel_info::v1::client::{zcosmic_toplevel_handle_v1, zcosmic_toplevel_info_v1};
use cosmic_protocols::toplevel_management::v1::client::zcosmic_toplevel_manager_v1;
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1, zwlr_data_control_manager_v1, zwlr_data_control_offer_v1,
    zwlr_data_control_source_v1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1, zwlr_foreign_toplevel_manager_v1,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_layer, delegate_output, delegate_pointer, delegate_registry,
    delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use smooth_compose::{Bitmap, Gfx};
use smooth_core::config::{Edge, Hide};
use smooth_platform::clipboard::{self, Clip, NativeOffer};
use smooth_platform::util::{ensure_wayland_env, Monitor};
use smooth_platform::wins::{Change as WinChange, Win, WinCmd};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::io::{AsFd, FromRawFd, OwnedFd};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use tiny_skia::PixmapMut;
use wayland_client::{
    event_created_child,
    globals::registry_queue_init,
    protocol::{
        wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_keyboard,
        wl_output, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm, wl_surface,
    },
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
};

type MimePayload = Arc<Vec<(String, Vec<u8>)>>;
const OWN_CLIP_MIME: &str = "application/x-smooth-pop-own";

struct OutputSurface {
    monitor_id: isize,
    output: wl_output::WlOutput,
    layer: LayerSurface,
    strut: LayerSurface, // Thin companion surface reserving `exclusive_zone` so maximized windows sit above the bar
    pool: SlotPool,
    strut_pool: SlotPool,
    width: u32,
    height: u32,
    scale: i32,
    configured: bool,
    strut_configured: bool,
    frame_pending: bool,
    frame_requested_at: Option<Instant>,
    needs_redraw: bool,
    last_region: Vec<(i32, i32, i32, i32)>,
    last_kb_mode: KeyboardInteractivity,
    last_exclusive: i32,
    last_edge: Edge,
    last_bounds: Option<(i32, i32, i32, i32)>,
    slot_dirty: HashMap<usize, (i32, i32, i32, i32)>,
    night_layer: Option<LayerSurface>,
    night_viewport: Option<wp_viewport::WpViewport>,
    night_pool: Option<SlotPool>,
}

#[derive(Clone, PartialEq)]
enum ToplevelHandle {
    Cosmic(zcosmic_toplevel_handle_v1::ZcosmicToplevelHandleV1),
    Wlr(zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1),
}

struct CosmicWin {
    id: isize,
    handle: ToplevelHandle,
    title: String,
    app_id: String,
    outputs: Vec<wl_output::WlOutput>,
    minimized: bool,
    maximized: bool,
    activated: bool,
    fullscreen: bool,
}

pub struct WaylandRuntime {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    qh: QueueHandle<Self>,

    app: App,
    surfaces: Vec<OutputSurface>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    primary_seat: Option<wl_seat::WlSeat>,
    xkb: Xkb,
    pointer_monitor: isize,

    // COSMIC & wlroots foreign-toplevel protocols (supports COSMIC, Hyprland, Sway, Wayfire, Labwc, Niri, etc.)
    _cosmic_info: Option<zcosmic_toplevel_info_v1::ZcosmicToplevelInfoV1>,
    cosmic_mgr: Option<zcosmic_toplevel_manager_v1::ZcosmicToplevelManagerV1>,
    _wlr_mgr: Option<zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1>,
    cosmic_wins: Vec<CosmicWin>,
    next_win_id: isize,
    stashed_desktop_restore: Vec<isize>,
    win_cmd_rx: mpsc::Receiver<WinCmd>,

    // Pure-Rust Wayland clipboard (`zwlr_data_control_v1`) & drag-and-drop (`wl_data_device_manager`)
    conn: Connection,
    data_control_mgr: Option<zwlr_data_control_manager_v1::ZwlrDataControlManagerV1>,
    data_control_device: Option<zwlr_data_control_device_v1::ZwlrDataControlDeviceV1>,
    dc_offers: HashMap<zwlr_data_control_offer_v1::ZwlrDataControlOfferV1, Vec<String>>,
    active_dc_source: Option<zwlr_data_control_source_v1::ZwlrDataControlSourceV1>,
    clip_write_rx: mpsc::Receiver<NativeOffer>,

    data_device_mgr: Option<wl_data_device_manager::WlDataDeviceManager>,
    wl_data_device: Option<wl_data_device::WlDataDevice>,
    dnd_offers: HashMap<wl_data_offer::WlDataOffer, Vec<String>>,
    current_dnd: Option<(wl_data_offer::WlDataOffer, Option<String>)>,
    active_drag_source: Option<wl_data_source::WlDataSource>,
    drag_icon_surface: Option<wl_surface::WlSurface>,
    drag_icon_pool: Option<SlotPool>,
    viewporter: Option<wp_viewporter::WpViewporter>,
}

pub fn run(trial: bool, hands_off: bool) -> Result<(), String> {
    ensure_wayland_env();
    let conn = Connection::connect_to_env().map_err(|e| {
        format!(
            "Could not connect to Wayland compositor ({e}). Make sure WAYLAND_DISPLAY is active, or use `smooth-pop --render` for headless PNG rendering."
        )
    })?;

    let (globals, event_queue) = registry_queue_init::<WaylandRuntime>(&conn).map_err(|e| e.to_string())?;
    let qh = event_queue.handle();

    let compositor = CompositorState::bind(&globals, &qh).map_err(|e| format!("wl_compositor: {e}"))?;
    let layer_shell = LayerShell::bind(&globals, &qh).map_err(|e| {
        format!("zwlr_layer_shell_v1 not supported by this Wayland compositor ({e}). Supported on COSMIC, Hyprland, Sway, KDE Plasma Wayland, Wayfire, Niri, Labwc (not GNOME Mutter).")
    })?;
    let shm = Shm::bind(&globals, &qh).map_err(|e| format!("wl_shm: {e}"))?;

    // Prefer COSMIC toplevel protocol if offered (`cosmic-comp`), else fall back to `zwlr_foreign_toplevel_manager_v1` (Hyprland, Sway, Wayfire, Labwc, etc.)
    let mut cosmic_info = None;
    let mut cosmic_mgr = None;
    let mut wlr_toplevel_global = None;
    let mut data_control_mgr = None;
    let mut data_device_mgr = None;
    let mut viewporter = None;
    globals.contents().with_list(|list| {
        for g in list {
            if g.interface == "zcosmic_toplevel_info_v1" {
                cosmic_info = Some(globals.registry().bind::<zcosmic_toplevel_info_v1::ZcosmicToplevelInfoV1, _, _>(
                    g.name,
                    1,
                    &qh,
                    (),
                ));
            } else if g.interface == "zcosmic_toplevel_manager_v1" {
                cosmic_mgr = Some(globals.registry().bind::<zcosmic_toplevel_manager_v1::ZcosmicToplevelManagerV1, _, _>(
                    g.name,
                    g.version.min(4),
                    &qh,
                    (),
                ));
            } else if g.interface == "zwlr_foreign_toplevel_manager_v1" {
                wlr_toplevel_global = Some((g.name, g.version.min(3)));
            } else if g.interface == "zwlr_data_control_manager_v1" {
                data_control_mgr = Some(globals.registry().bind::<zwlr_data_control_manager_v1::ZwlrDataControlManagerV1, _, _>(
                    g.name,
                    g.version.min(2),
                    &qh,
                    (),
                ));
            } else if g.interface == "wl_data_device_manager" {
                data_device_mgr = Some(globals.registry().bind::<wl_data_device_manager::WlDataDeviceManager, _, _>(
                    g.name,
                    g.version.min(3),
                    &qh,
                    (),
                ));
            } else if g.interface == "wp_viewporter" {
                viewporter = Some(globals.registry().bind::<wp_viewporter::WpViewporter, _, _>(
                    g.name,
                    1,
                    &qh,
                    (),
                ));
            }
        }
    });
    let wlr_mgr = if cosmic_info.is_none() {
        wlr_toplevel_global.map(|(name, ver)| {
            globals
                .registry()
                .bind::<zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1, _, _>(name, ver, &qh, ())
        })
    } else {
        None
    };

    let mut event_loop: EventLoop<WaylandRuntime> = EventLoop::try_new().map_err(|e| e.to_string())?;
    let loop_handle = event_loop.handle();
    let (ping, ping_source) = make_ping().map_err(|e| e.to_string())?;

    let ping_for_jobs = ping.clone();
    let gfx = Gfx::new()?;
    let app = App::new(
        gfx,
        trial,
        hands_off,
        Arc::new(move || {
            ping_for_jobs.ping();
        }),
    );

    let _ipc_listener = guard::listen_ipc(&app.link)?;
    if !trial && app.st.cfg.general.replace_taskbar {
        guard::start_panel_guard();
    }

    let (win_cmd_tx, win_cmd_rx) = mpsc::channel::<WinCmd>();
    let ping_for_wins = ping.clone();
    smooth_platform::wins::set_command_sink(move |cmd| {
        let _ = win_cmd_tx.send(cmd);
        ping_for_wins.ping();
    });

    let (clip_write_tx, clip_write_rx) = mpsc::channel::<NativeOffer>();
    if data_control_mgr.is_some() {
        let ping_for_clip = ping.clone();
        clipboard::set_wayland_writer(move |offer| {
            let _ = clip_write_tx.send(offer);
            ping_for_clip.ping();
        });
    }

    let mut runtime = WaylandRuntime {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        layer_shell,
        shm,
        qh: qh.clone(),
        app,
        surfaces: Vec::new(),
        pointer: None,
        keyboard: None,
        primary_seat: None,
        xkb: Xkb::new(),
        pointer_monitor: 1,
        _cosmic_info: cosmic_info,
        cosmic_mgr,
        _wlr_mgr: wlr_mgr,
        cosmic_wins: Vec::new(),
        next_win_id: 1,
        stashed_desktop_restore: Vec::new(),
        win_cmd_rx,
        conn: conn.clone(),
        data_control_mgr,
        data_control_device: None,
        dc_offers: HashMap::new(),
        active_dc_source: None,
        clip_write_rx,
        data_device_mgr,
        wl_data_device: None,
        dnd_offers: HashMap::new(),
        current_dnd: None,
        active_drag_source: None,
        drag_icon_surface: None,
        drag_icon_pool: None,
        viewporter,
    };

    WaylandSource::new(conn.clone(), event_queue)
        .insert(loop_handle.clone())
        .map_err(|e| e.to_string())?;

    loop_handle
        .insert_source(ping_source, |_, _, rt| {
            rt.drain_and_refresh();
        })
        .map_err(|e| e.to_string())?;

    // Gentle 1-second heartbeat ONLY for clock minute transitions, running timers, or active stats islands
    loop_handle
        .insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, rt| {
            rt.drain_and_refresh();
            TimeoutAction::ToDuration(Duration::from_secs(1))
        })
        .map_err(|e| e.to_string())?;

    while !runtime.app.should_quit {
        event_loop
            .dispatch(Some(Duration::from_millis(250)), &mut runtime)
            .map_err(|e| e.to_string())?;
        runtime.process_win_cmds();
        if runtime.app.dirty != 0 {
            runtime.drain_and_refresh();
        }
        let _ = conn.flush();
    }

    guard::cleanup_socket();
    Ok(())
}

impl WaylandRuntime {
    fn drain_and_refresh(&mut self) {
        self.process_win_cmds();
        self.process_clip_writes();
        self.app.process_messages();
        let had_dirty = self.app.dirty != 0;
        self.app.sync_overlays();
        if had_dirty {
            for s in &mut self.surfaces {
                s.needs_redraw = true;
            }
        }
        self.sync_surface_props_and_draw();
    }

    fn set_win_minimized(&self, handle: &ToplevelHandle, on: bool) {
        match handle {
            ToplevelHandle::Cosmic(h) => {
                if let Some(mgr) = &self.cosmic_mgr {
                    if on {
                        mgr.set_minimized(h);
                    } else {
                        mgr.unset_minimized(h);
                    }
                }
            }
            ToplevelHandle::Wlr(h) => {
                if on {
                    h.set_minimized();
                } else {
                    h.unset_minimized();
                }
            }
        }
    }

    fn process_win_cmds(&mut self) {
        while let Ok(cmd) = self.win_cmd_rx.try_recv() {
            match cmd {
                WinCmd::Activate(id) => {
                    if let (Some(w), Some(seat)) = (self.cosmic_wins.iter().find(|w| w.id == id), &self.primary_seat) {
                        let handle = w.handle.clone();
                        if w.minimized {
                            self.set_win_minimized(&handle, false);
                        }
                        match &handle {
                            ToplevelHandle::Cosmic(h) => {
                                if let Some(mgr) = &self.cosmic_mgr {
                                    mgr.activate(h, seat);
                                }
                            }
                            ToplevelHandle::Wlr(h) => h.activate(seat),
                        }
                    }
                }
                WinCmd::Close(id) => {
                    if let Some(w) = self.cosmic_wins.iter().find(|w| w.id == id) {
                        match &w.handle {
                            ToplevelHandle::Cosmic(h) => {
                                if let Some(mgr) = &self.cosmic_mgr {
                                    mgr.close(h);
                                }
                            }
                            ToplevelHandle::Wlr(h) => h.close(),
                        }
                    }
                }
                WinCmd::Minimize(id, on) => {
                    if let Some(h) = self.cosmic_wins.iter().find(|w| w.id == id).map(|w| w.handle.clone()) {
                        self.set_win_minimized(&h, on);
                    }
                }
                WinCmd::Maximize(id, on) => {
                    if let Some(w) = self.cosmic_wins.iter().find(|w| w.id == id) {
                        match &w.handle {
                            ToplevelHandle::Cosmic(h) => {
                                if let Some(mgr) = &self.cosmic_mgr {
                                    if on {
                                        mgr.set_maximized(h);
                                    } else {
                                        mgr.unset_maximized(h);
                                    }
                                }
                            }
                            ToplevelHandle::Wlr(h) => {
                                if on {
                                    h.set_maximized();
                                } else {
                                    h.unset_maximized();
                                }
                            }
                        }
                    }
                }
                WinCmd::ToggleDesktop => {
                    let visible: Vec<isize> = self.cosmic_wins.iter().filter(|w| !w.minimized).map(|w| w.id).collect();
                    if !visible.is_empty() {
                        self.stashed_desktop_restore = visible.clone();
                        for id in visible {
                            if let Some(h) = self.cosmic_wins.iter().find(|w| w.id == id).map(|w| w.handle.clone()) {
                                self.set_win_minimized(&h, true);
                            }
                        }
                    } else {
                        let restore_ids: Vec<isize> = self.stashed_desktop_restore.drain(..).collect();
                        for id in restore_ids {
                            if let Some(h) = self.cosmic_wins.iter().find(|w| w.id == id).map(|w| w.handle.clone()) {
                                self.set_win_minimized(&h, false);
                            }
                        }
                    }
                }
            }
        }
    }

    fn rebuild_monitors(&mut self) {
        let mut monitors = Vec::new();
        let mut output_map: HashMap<isize, wl_output::WlOutput> = HashMap::new();
        for (idx, output) in self.output_state.outputs().enumerate() {
            let id = (idx + 1) as isize;
            let info = self.output_state.info(&output);
            let name = info
                .as_ref()
                .and_then(|i| i.name.clone())
                .unwrap_or_else(|| format!("Output-{id}"));
            let (mut w, mut h) = (1920, 1080);
            let mut scale = 1.0f32;
            let (mut x, mut y) = (0, 0);
            if let Some(inf) = info {
                scale = (inf.scale_factor.max(1)) as f32;
                x = inf.location.0;
                y = inf.location.1;
                if let Some((ls_w, ls_h)) = inf.logical_size {
                    if ls_w > 0 && ls_h > 0 {
                        w = (ls_w as f32 * scale).round() as i32;
                        h = (ls_h as f32 * scale).round() as i32;
                    }
                } else if let Some(mode) = inf.modes.iter().find(|m| m.current).or_else(|| inf.modes.first()) {
                    w = mode.dimensions.0;
                    h = mode.dimensions.1;
                }
            }
            output_map.insert(id, output);
            monitors.push(Monitor {
                id,
                name,
                x,
                y,
                w,
                h,
                scale,
                primary: idx == 0,
            });
        }
        if monitors.is_empty() {
            return;
        }
        self.app.set_monitors(monitors);
        self.app.sync_overlays();

        // Reconcile per-output Wayland layer surfaces
        let wanted_ids: Vec<isize> = self.app.overlays.iter().map(|o| o.m.id).collect();
        self.surfaces.retain(|s| wanted_ids.contains(&s.monitor_id));

        for mon_id in wanted_ids {
            if self.surfaces.iter().any(|s| s.monitor_id == mon_id) {
                continue;
            }
            let Some(output) = output_map.get(&mon_id).cloned() else { continue };
            let wl_surf = self.compositor.create_surface(&self.qh);
            let layer = self.layer_shell.create_layer_surface(
                &self.qh,
                wl_surf,
                Layer::Top,
                Some("smooth-overlay"),
                Some(&output),
            );
            layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.commit();

            // Companion strut surface to reserve bar space so maximized COSMIC windows stop cleanly above Smooth!
            let strut_wl = self.compositor.create_surface(&self.qh);
            let strut = self.layer_shell.create_layer_surface(
                &self.qh,
                strut_wl,
                Layer::Bottom,
                Some("smooth-strut"),
                Some(&output),
            );
            let edge = self.app.st.cfg.bar.edge;
            let anchor = match edge {
                Edge::Bottom => Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                Edge::Top => Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
            };
            let exclusive = if self.app.st.cfg.bar.hide == Hide::Never {
                STRIP.ceil() as i32
            } else {
                0
            };
            strut.set_anchor(anchor);
            strut.set_size(0, STRIP.ceil() as u32);
            strut.set_exclusive_zone(exclusive);
            strut.set_keyboard_interactivity(KeyboardInteractivity::None);
            if let Ok(empty_reg) = Region::new(&self.compositor) {
                strut.wl_surface().set_input_region(Some(empty_reg.wl_region()));
            }
            strut.commit();

            let pool = SlotPool::new(1920 * 1080 * 4, &self.shm).expect("shm pool");
            let strut_pool = SlotPool::new(64 * 4, &self.shm).expect("strut shm pool");
            self.surfaces.push(OutputSurface {
                monitor_id: mon_id,
                output,
                layer,
                strut,
                pool,
                strut_pool,
                width: 1920,
                height: 1080,
                scale: 1,
                configured: false,
                strut_configured: false,
                frame_pending: false,
                frame_requested_at: None,
                needs_redraw: true,
                last_region: Vec::new(),
                last_kb_mode: KeyboardInteractivity::None,
                last_exclusive: exclusive,
                last_edge: edge,
                last_bounds: None,
                slot_dirty: HashMap::new(),
                night_layer: None,
                night_viewport: None,
                night_pool: None,
            });
        }
    }

    fn sync_surface_props_and_draw(&mut self) {
        let wants_kb = if self.app.wants_keyboard() {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        };
        let night_on = self.app.st.cfg.look.night_light;
        let edge = self.app.st.cfg.bar.edge;
        let exclusive = if self.app.st.cfg.bar.hide == Hide::Never {
            STRIP.ceil() as i32
        } else {
            0
        };
        let qh = self.qh.clone();
        for idx in 0..self.surfaces.len() {
            if night_on && self.surfaces[idx].night_layer.is_none() {
                let nl_wl = self.compositor.create_surface(&qh);
                let nl = self.layer_shell.create_layer_surface(
                    &qh,
                    nl_wl,
                    Layer::Overlay,
                    Some("smooth-night-light"),
                    Some(&self.surfaces[idx].output),
                );
                nl.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
                nl.set_exclusive_zone(-1);
                nl.set_keyboard_interactivity(KeyboardInteractivity::None);
                if let Ok(empty_reg) = Region::new(&self.compositor) {
                    nl.wl_surface().set_input_region(Some(empty_reg.wl_region()));
                }
                let vp = self
                    .viewporter
                    .as_ref()
                    .map(|v| v.get_viewport(nl.wl_surface(), &qh, ()));
                nl.commit();
                self.surfaces[idx].night_viewport = vp;
                self.surfaces[idx].night_layer = Some(nl);
            } else if !night_on && self.surfaces[idx].night_layer.is_some() {
                if let Some(vp) = self.surfaces[idx].night_viewport.take() {
                    vp.destroy();
                }
                self.surfaces[idx].night_layer = None;
                self.surfaces[idx].night_pool = None;
            }
            if self.surfaces[idx].frame_pending
                && self.surfaces[idx]
                    .frame_requested_at
                    .is_some_and(|t| t.elapsed() > Duration::from_millis(120))
            {
                self.surfaces[idx].frame_pending = false;
                self.surfaces[idx].frame_requested_at = None;
            }
            let mut commit_needed = false;
            if self.surfaces[idx].last_kb_mode != wants_kb {
                self.surfaces[idx].last_kb_mode = wants_kb;
                self.surfaces[idx].layer.set_keyboard_interactivity(wants_kb);
                commit_needed = true;
            }
            if self.surfaces[idx].last_edge != edge || self.surfaces[idx].last_exclusive != exclusive {
                self.surfaces[idx].last_edge = edge;
                self.surfaces[idx].last_exclusive = exclusive;
                let anchor = match edge {
                    Edge::Bottom => Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                    Edge::Top => Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
                };
                self.surfaces[idx].strut.set_anchor(anchor);
                self.surfaces[idx].strut.set_exclusive_zone(exclusive);
                self.surfaces[idx].strut.commit();
            }
            if self.surfaces[idx].configured && self.surfaces[idx].needs_redraw && !self.surfaces[idx].frame_pending {
                self.draw_surface(idx, &qh);
            } else if commit_needed && self.surfaces[idx].configured {
                self.surfaces[idx].layer.wl_surface().commit();
            }
        }
    }

    fn draw_surface(&mut self, idx: usize, qh: &QueueHandle<Self>) {
        let mon_id = self.surfaces[idx].monitor_id;
        let pw = self.surfaces[idx].width.max(1);
        let ph = self.surfaces[idx].height.max(1);
        let scale = self.surfaces[idx].scale.max(1);
        let modal_open = self.app.wants_keyboard();
        let motion = self.app.motion();
        let now = Instant::now();

        let Some(overlay_idx) = self.app.overlays.iter().position(|o| o.m.id == mon_id) else { return };
        // Ensure overlay physical dimensions match configured Wayland buffer size * scale
        let phys_w = (pw as i32) * scale;
        let phys_h = (ph as i32) * scale;
        if self.app.overlays[overlay_idx].m.w != phys_w || self.app.overlays[overlay_idx].m.h != phys_h {
            self.app.overlays[overlay_idx].m.w = phys_w;
            self.app.overlays[overlay_idx].m.h = phys_h;
            self.app.overlays[overlay_idx].m.scale = scale as f32;
            self.app.overlays[overlay_idx].sync(&self.app.st, &self.app.shown, crate::views::topic::ALL, motion);
        }

        let buf_w = phys_w as u32;
        let buf_h = phys_h as u32;
        let stride = (buf_w * 4) as i32;
        let surf = &mut self.surfaces[idx];
        let Ok((buffer, canvas)) = surf.pool.create_buffer(
            buf_w as i32,
            buf_h as i32,
            stride,
            wl_shm::Format::Argb8888,
        ) else {
            return;
        };

        let slot_ptr = canvas.as_ptr() as usize;
        if let Some(&prev_r) = surf.slot_dirty.get(&slot_ptr) {
            clear_rect_bytes(canvas, buf_w, buf_h, prev_r);
        } else {
            canvas.fill(0);
        }

        let cur_bounds = self.app.overlays[overlay_idx].paint_bounds(now);
        let animating = if let Some(mut pm) = PixmapMut::from_bytes(canvas, buf_w, buf_h) {
            let anim = self.app.overlays[overlay_idx].render(&mut pm, &self.app.st, motion, now);
            let post_bounds = union_bounds(cur_bounds, self.app.overlays[overlay_idx].paint_bounds(now));
            if let Some(rb_rect) = post_bounds {
                swap_rb_rect(pm.data_mut(), buf_w, buf_h, rb_rect);
                surf.slot_dirty.insert(slot_ptr, rb_rect);
            } else {
                surf.slot_dirty.insert(slot_ptr, (0, 0, 0, 0));
            }
            anim
        } else {
            false
        };

        let latest_bounds = surf.slot_dirty.get(&slot_ptr).copied().filter(|r| r.0 < r.2 && r.1 < r.3);
        let dmg_bounds = union_bounds(latest_bounds, surf.last_bounds);
        surf.last_bounds = latest_bounds;

        // Update Wayland input region (`wl_region` uses surface-local logical coordinates `pw x ph`)
        let phys_regions = self.app.overlays[overlay_idx].input_regions(&self.app.st, modal_open, now);
        let logical_regions: Vec<(i32, i32, i32, i32)> = phys_regions
            .into_iter()
            .map(|(x, y, w, h)| (x / scale, y / scale, (w + scale - 1) / scale, (h + scale - 1) / scale))
            .collect();
        if logical_regions != surf.last_region {
            if let Ok(reg) = Region::new(&self.compositor) {
                for &(rx, ry, rw, rh) in &logical_regions {
                    reg.add(rx, ry, rw, rh);
                }
                surf.layer.wl_surface().set_input_region(Some(reg.wl_region()));
                surf.last_region = logical_regions;
            }
        }

        let wl_s = surf.layer.wl_surface().clone();
        wl_s.set_buffer_scale(scale);
        let _ = buffer.attach_to(&wl_s);
        if let Some((dx0, dy0, dx1, dy1)) = dmg_bounds {
            wl_s.damage_buffer(dx0, dy0, (dx1 - dx0).max(1), (dy1 - dy0).max(1));
        } else {
            wl_s.damage_buffer(0, 0, 1, 1);
        }

        // Always request a Wayland vblank frame callback so 500–1000Hz pointer/keyboard events coalesce cleanly!
        wl_s.frame(qh, wl_s.clone());
        surf.frame_pending = true;
        surf.frame_requested_at = Some(now);
        surf.needs_redraw = animating;
        wl_s.commit();
    }

    fn publish_cosmic_windows(&self, change: WinChange) {
        let mut wins = Vec::with_capacity(self.cosmic_wins.len());
        let mut active = 0isize;
        let mut fullscreens = Vec::new();

        for cw in &self.cosmic_wins {
            let mon = cw
                .outputs
                .first()
                .and_then(|o| self.surfaces.iter().find(|s| s.output == *o).map(|s| s.monitor_id))
                .unwrap_or(1);
            if cw.activated {
                active = cw.id;
            }
            if cw.fullscreen {
                fullscreens.push((cw.id, mon));
            }
            wins.push(Win {
                hwnd: cw.id,
                title: cw.title.clone(),
                aumid: cw.app_id.clone(),
                exe: String::new(),
                pid: 0,
                minimized: cw.minimized,
                monitor: mon,
            });
        }
        smooth_platform::wins::publish_wayland_state(wins, active, fullscreens, change);
    }
}

impl CompositorHandler for WaylandRuntime {
    fn scale_factor_changed(&mut self, _: &Connection, qh: &QueueHandle<Self>, surface: &wl_surface::WlSurface, new_factor: i32) {
        if let Some(idx) = self.surfaces.iter().position(|s| s.layer.wl_surface() == surface) {
            let nf = new_factor.max(1);
            if self.surfaces[idx].scale != nf {
                self.surfaces[idx].scale = nf;
                self.surfaces[idx].slot_dirty.clear();
                self.surfaces[idx].last_bounds = None;
            }
            self.surfaces[idx].needs_redraw = true;
            if self.surfaces[idx].configured && !self.surfaces[idx].frame_pending {
                self.draw_surface(idx, qh);
            }
        }
    }

    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}

    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, surface: &wl_surface::WlSurface, _time: u32) {
        if let Some(idx) = self.surfaces.iter().position(|s| s.layer.wl_surface() == surface) {
            self.surfaces[idx].frame_pending = false;
            self.surfaces[idx].frame_requested_at = None;
            self.app.process_messages();
            let had_dirty = self.app.dirty != 0;
            self.app.sync_overlays();
            if had_dirty {
                for s in &mut self.surfaces {
                    s.needs_redraw = true;
                }
            }
            if self.surfaces[idx].needs_redraw && self.surfaces[idx].configured {
                self.draw_surface(idx, qh);
            }
        }
    }

    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for WaylandRuntime {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.rebuild_monitors();
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.rebuild_monitors();
    }
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.rebuild_monitors();
    }
}

impl LayerShellHandler for WaylandRuntime {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        for s in &mut self.surfaces {
            if s.night_layer.as_ref() == Some(layer) {
                if let Some(vp) = s.night_viewport.take() {
                    vp.destroy();
                }
                s.night_layer = None;
                s.night_pool = None;
                return;
            }
        }
        self.surfaces.retain(|s| &s.layer != layer);
    }

    fn configure(&mut self, _: &Connection, qh: &QueueHandle<Self>, layer: &LayerSurface, configure: LayerSurfaceConfigure, _: u32) {
        if let Some(idx) = self.surfaces.iter().position(|s| &s.layer == layer) {
            let mut resized = false;
            if configure.new_size.0 > 0 && self.surfaces[idx].width != configure.new_size.0 {
                self.surfaces[idx].width = configure.new_size.0;
                resized = true;
            }
            if configure.new_size.1 > 0 && self.surfaces[idx].height != configure.new_size.1 {
                self.surfaces[idx].height = configure.new_size.1;
                resized = true;
            }
            if resized {
                self.surfaces[idx].slot_dirty.clear();
                self.surfaces[idx].last_bounds = None;
            }
            self.surfaces[idx].configured = true;
            self.surfaces[idx].needs_redraw = true;
            if !self.surfaces[idx].frame_pending {
                self.draw_surface(idx, qh);
            }
            return;
        }
        if let Some(idx) = self.surfaces.iter().position(|s| &s.strut == layer) {
            self.surfaces[idx].strut_configured = true;
            let w = configure.new_size.0.max(1) as i32;
            let h = configure.new_size.1.max(1) as i32;
            if let Ok((buf, canvas)) = self.surfaces[idx].strut_pool.create_buffer(1, 1, 4, wl_shm::Format::Argb8888) {
                canvas.fill(0);
                let ws = self.surfaces[idx].strut.wl_surface();
                let _ = buf.attach_to(ws);
                ws.damage_buffer(0, 0, w, h);
                ws.commit();
            }
            return;
        }
        if let Some(idx) = self.surfaces.iter().position(|s| s.night_layer.as_ref() == Some(layer)) {
            let w = configure.new_size.0.max(self.surfaces[idx].width).max(1) as i32;
            let h = configure.new_size.1.max(self.surfaces[idx].height).max(1) as i32;
            // Warm 3400K eye-care amber tint in premultiplied ARGB8888 little-endian [B, G, R, A]
            let warm_px = [4u8, 25u8, 48u8, 46u8];
            let has_vp = self.surfaces[idx].night_viewport.is_some();
            if has_vp && self.surfaces[idx].night_pool.is_none() {
                self.surfaces[idx].night_pool = SlotPool::new(16, &self.shm).ok();
            } else if !has_vp {
                let bytes = (w as usize) * (h as usize) * 4;
                self.surfaces[idx].night_pool = SlotPool::new(bytes, &self.shm).ok();
            }
            let surf = &mut self.surfaces[idx];
            if let Some(vp) = &surf.night_viewport {
                if let (Some(pool), Some(nl)) = (&mut surf.night_pool, &surf.night_layer) {
                    if let Ok((buf, canvas)) = pool.create_buffer(1, 1, 4, wl_shm::Format::Argb8888) {
                        canvas[..4].copy_from_slice(&warm_px);
                        let ws = nl.wl_surface();
                        vp.set_destination(w, h);
                        let _ = buf.attach_to(ws);
                        ws.damage_buffer(0, 0, 1, 1);
                        ws.commit();
                    }
                }
            } else if let (Some(pool), Some(nl)) = (&mut surf.night_pool, &surf.night_layer) {
                if let Ok((buf, canvas)) = pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) {
                    for px in canvas.chunks_exact_mut(4) {
                        px.copy_from_slice(&warm_px);
                    }
                    let ws = nl.wl_surface();
                    let _ = buf.attach_to(ws);
                    ws.damage_buffer(0, 0, w, h);
                    ws.commit();
                }
            }
        }
    }
}

impl SeatHandler for WaylandRuntime {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if self.primary_seat.is_none() {
            self.primary_seat = Some(seat.clone());
        }
        self.ensure_seat_data_devices(&seat, qh);
    }
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, cap: Capability) {
        if self.primary_seat.is_none() {
            self.primary_seat = Some(seat.clone());
        }
        self.ensure_seat_data_devices(&seat, qh);
        match cap {
            Capability::Pointer if self.pointer.is_none() => {
                self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
            }
            Capability::Keyboard if self.keyboard.is_none() => {
                self.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            _ => {}
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, cap: Capability) {
        match cap {
            Capability::Pointer => {
                if let Some(p) = self.pointer.take() {
                    p.release();
                }
            }
            Capability::Keyboard => {
                if let Some(k) = self.keyboard.take() {
                    k.release();
                }
            }
            _ => {}
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for WaylandRuntime {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        let mut any = false;
        for ev in events {
            let Some(surf_idx) = self.surfaces.iter().position(|s| s.layer.wl_surface() == &ev.surface) else { continue };
            let mon_id = self.surfaces[surf_idx].monitor_id;
            let wl_scale = self.surfaces[surf_idx].scale.max(1) as f32;
            let ui_scale = self
                .app
                .overlays
                .iter()
                .find(|o| o.m.id == mon_id)
                .map_or(wl_scale, |o| o.scale);
            // Convert Wayland surface-logical `(x, y)` -> physical -> Smooth UI units
            let lx = (ev.position.0 as f32 * wl_scale) / ui_scale;
            let ly = (ev.position.1 as f32 * wl_scale) / ui_scale;
            self.pointer_monitor = mon_id;

            match ev.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    if let Some((take_id, drag_serial)) = self.app.take_drag_threshold(mon_id, lx, ly) {
                        self.start_wayland_drag(&ev.surface, take_id, drag_serial);
                        self.surfaces[surf_idx].needs_redraw = true;
                        any = true;
                        continue;
                    }
                    if self.app.pointer_moved(mon_id, lx, ly) || self.app.dirty != 0 {
                        self.surfaces[surf_idx].needs_redraw = true;
                        any = true;
                    }
                }
                PointerEventKind::Leave { .. } => {
                    self.app.pointer_left(mon_id);
                    self.surfaces[surf_idx].needs_redraw = true;
                    any = true;
                }
                PointerEventKind::Press { button, serial, .. } => {
                    self.app.pointer_button_serial(mon_id, lx, ly, button, true, serial);
                    self.surfaces[surf_idx].needs_redraw = true;
                    any = true;
                }
                PointerEventKind::Release { button, serial, .. } => {
                    self.app.pointer_button_serial(mon_id, lx, ly, button, false, serial);
                    self.surfaces[surf_idx].needs_redraw = true;
                    any = true;
                }
                PointerEventKind::Axis { vertical, .. } => {
                    let dy = if vertical.absolute.abs() > 0.01 {
                        vertical.absolute as f32 * 2.4
                    } else {
                        vertical.discrete as f32 * 36.0
                    };
                    if dy.abs() > 0.01 && self.app.pointer_scroll(mon_id, lx, ly, dy) {
                        self.surfaces[surf_idx].needs_redraw = true;
                        any = true;
                    }
                }
            }
        }
        if any {
            self.drain_and_refresh();
        }
    }
}

impl ShmHandler for WaylandRuntime {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for WaylandRuntime {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap { format, fd, size } => {
                if matches!(format, WEnum::Value(wl_keyboard::KeymapFormat::XkbV1)) {
                    use std::os::unix::io::AsFd;
                    state.xkb.load_keymap(fd.as_fd(), size);
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                state.xkb.update_modifiers(mods_depressed, mods_latched, mods_locked, group);
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } => {
                let (sym, utf8) = state.xkb.translate(key);
                let mods = state.xkb.mods;
                state.app.key_pressed(sym, &utf8, mods);
                for s in &mut state.surfaces {
                    s.needs_redraw = true;
                }
                state.drain_and_refresh();
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_region::WlRegion, ()> for WaylandRuntime {
    fn event(_: &mut Self, _: &wl_region::WlRegion, _: wl_region::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wp_viewporter::WpViewporter, ()> for WaylandRuntime {
    fn event(_: &mut Self, _: &wp_viewporter::WpViewporter, _: wp_viewporter::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wp_viewport::WpViewport, ()> for WaylandRuntime {
    fn event(_: &mut Self, _: &wp_viewport::WpViewport, _: wp_viewport::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

// COSMIC toplevel protocol handlers
impl Dispatch<zcosmic_toplevel_info_v1::ZcosmicToplevelInfoV1, ()> for WaylandRuntime {
    fn event(
        state: &mut Self,
        _: &zcosmic_toplevel_info_v1::ZcosmicToplevelInfoV1,
        event: zcosmic_toplevel_info_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zcosmic_toplevel_info_v1::Event::Toplevel { toplevel } = event {
            let id = state.next_win_id;
            state.next_win_id += 1;
            state.cosmic_wins.push(CosmicWin {
                id,
                handle: ToplevelHandle::Cosmic(toplevel),
                title: String::new(),
                app_id: String::new(),
                outputs: Vec::new(),
                minimized: false,
                maximized: false,
                activated: false,
                fullscreen: false,
            });
        }
    }

    event_created_child!(
        WaylandRuntime,
        zcosmic_toplevel_info_v1::ZcosmicToplevelInfoV1,
        [
            zcosmic_toplevel_info_v1::EVT_TOPLEVEL_OPCODE => (zcosmic_toplevel_handle_v1::ZcosmicToplevelHandleV1, ()),
        ]
    );
}

impl Dispatch<zcosmic_toplevel_handle_v1::ZcosmicToplevelHandleV1, ()> for WaylandRuntime {
    fn event(
        state: &mut Self,
        handle: &zcosmic_toplevel_handle_v1::ZcosmicToplevelHandleV1,
        event: zcosmic_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let key = ToplevelHandle::Cosmic(handle.clone());
        match event {
            zcosmic_toplevel_handle_v1::Event::Closed => {
                state.cosmic_wins.retain(|w| w.handle != key);
                handle.destroy();
                state.publish_cosmic_windows(WinChange::List);
            }
            zcosmic_toplevel_handle_v1::Event::Done => {
                state.publish_cosmic_windows(WinChange::List);
            }
            zcosmic_toplevel_handle_v1::Event::Title { title } => {
                if let Some(w) = state.cosmic_wins.iter_mut().find(|w| w.handle == key) {
                    w.title = title;
                }
            }
            zcosmic_toplevel_handle_v1::Event::AppId { app_id } => {
                if let Some(w) = state.cosmic_wins.iter_mut().find(|w| w.handle == key) {
                    w.app_id = app_id;
                }
            }
            zcosmic_toplevel_handle_v1::Event::OutputEnter { output } => {
                if let Some(w) = state.cosmic_wins.iter_mut().find(|w| w.handle == key) {
                    if !w.outputs.contains(&output) {
                        w.outputs.push(output);
                    }
                }
            }
            zcosmic_toplevel_handle_v1::Event::OutputLeave { output } => {
                if let Some(w) = state.cosmic_wins.iter_mut().find(|w| w.handle == key) {
                    w.outputs.retain(|o| o != &output);
                }
            }
            zcosmic_toplevel_handle_v1::Event::State { state: raw_bytes } => {
                if let Some(w) = state.cosmic_wins.iter_mut().find(|w| w.handle == key) {
                    apply_toplevel_state(w, &raw_bytes);
                }
            }
            _ => {}
        }
    }
}

fn apply_toplevel_state(w: &mut CosmicWin, raw_bytes: &[u8]) {
    w.maximized = false;
    w.minimized = false;
    w.activated = false;
    w.fullscreen = false;
    for chunk in raw_bytes.chunks_exact(4) {
        let code = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        match code {
            0 => w.maximized = true,
            1 => w.minimized = true,
            2 => w.activated = true,
            3 => w.fullscreen = true,
            _ => {}
        }
    }
}

// Standard `zwlr_foreign_toplevel_manager_v1` handlers (Hyprland, Sway, Wayfire, Labwc, Niri, River, etc.)
impl Dispatch<zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1, ()> for WaylandRuntime {
    fn event(
        state: &mut Self,
        _: &zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } = event {
            let id = state.next_win_id;
            state.next_win_id += 1;
            state.cosmic_wins.push(CosmicWin {
                id,
                handle: ToplevelHandle::Wlr(toplevel),
                title: String::new(),
                app_id: String::new(),
                outputs: Vec::new(),
                minimized: false,
                maximized: false,
                activated: false,
                fullscreen: false,
            });
        }
    }

    event_created_child!(
        WaylandRuntime,
        zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1,
        [
            zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1, ()),
        ]
    );
}

impl Dispatch<zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1, ()> for WaylandRuntime {
    fn event(
        state: &mut Self,
        handle: &zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let key = ToplevelHandle::Wlr(handle.clone());
        match event {
            zwlr_foreign_toplevel_handle_v1::Event::Closed => {
                state.cosmic_wins.retain(|w| w.handle != key);
                handle.destroy();
                state.publish_cosmic_windows(WinChange::List);
            }
            zwlr_foreign_toplevel_handle_v1::Event::Done => {
                state.publish_cosmic_windows(WinChange::List);
            }
            zwlr_foreign_toplevel_handle_v1::Event::Title { title } => {
                if let Some(w) = state.cosmic_wins.iter_mut().find(|w| w.handle == key) {
                    w.title = title;
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                if let Some(w) = state.cosmic_wins.iter_mut().find(|w| w.handle == key) {
                    w.app_id = app_id;
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::OutputEnter { output } => {
                if let Some(w) = state.cosmic_wins.iter_mut().find(|w| w.handle == key) {
                    if !w.outputs.contains(&output) {
                        w.outputs.push(output);
                    }
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::OutputLeave { output } => {
                if let Some(w) = state.cosmic_wins.iter_mut().find(|w| w.handle == key) {
                    w.outputs.retain(|o| o != &output);
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::State { state: raw_bytes } => {
                if let Some(w) = state.cosmic_wins.iter_mut().find(|w| w.handle == key) {
                    apply_toplevel_state(w, &raw_bytes);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zcosmic_toplevel_manager_v1::ZcosmicToplevelManagerV1, ()> for WaylandRuntime {
    fn event(
        _: &mut Self,
        _: &zcosmic_toplevel_manager_v1::ZcosmicToplevelManagerV1,
        _: zcosmic_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl WaylandRuntime {
    fn ensure_seat_data_devices(&mut self, seat: &wl_seat::WlSeat, qh: &QueueHandle<Self>) {
        if self.data_control_device.is_none() {
            if let Some(mgr) = &self.data_control_mgr {
                self.data_control_device = Some(mgr.get_data_device(seat, qh, ()));
                clipboard::set_native_active(true);
            }
        }
        if self.wl_data_device.is_none() {
            if let Some(mgr) = &self.data_device_mgr {
                self.wl_data_device = Some(mgr.get_data_device(seat, qh, ()));
            }
        }
    }

    fn process_clip_writes(&mut self) {
        let mut latest: Option<NativeOffer> = None;
        while let Ok(offer) = self.clip_write_rx.try_recv() {
            latest = Some(offer);
        }
        let Some(offer) = latest else { return };
        let (Some(mgr), Some(dev)) = (&self.data_control_mgr, &self.data_control_device) else {
            return;
        };
        let payload: MimePayload = Arc::new(offer.mimes);
        let src = mgr.create_data_source(&self.qh, payload.clone());
        src.offer(OWN_CLIP_MIME.to_string());
        for (mime, _) in payload.iter() {
            src.offer(mime.clone());
        }
        dev.set_selection(Some(&src));
        if let Some(old) = self.active_dc_source.replace(src) {
            old.destroy();
        }
        let _ = self.conn.flush();
    }

    fn cleanup_drag(&mut self) {
        if let Some(icon) = self.drag_icon_surface.take() {
            icon.destroy();
        }
        if let Some(src) = self.active_drag_source.take() {
            src.destroy();
        }
    }

    fn start_wayland_drag(&mut self, origin_surface: &wl_surface::WlSurface, take_id: u64, serial: u32) {
        let Some((mimes, thumb)) = self.app.build_drag_payload(take_id) else {
            return;
        };
        self.cleanup_drag();
        let (Some(mgr), Some(dev)) = (self.data_device_mgr.clone(), self.wl_data_device.clone()) else {
            return;
        };

        let payload: MimePayload = Arc::new(mimes);
        let src = mgr.create_data_source(&self.qh, payload.clone());
        for (mime, _) in payload.iter() {
            src.offer(mime.clone());
        }
        if src.version() >= 3 {
            src.set_actions(
                wl_data_device_manager::DndAction::Copy | wl_data_device_manager::DndAction::Move,
            );
        }

        // Build a crisp 72x72 rounded drag preview icon surface attached to the cursor
        let icon_surf = self.compositor.create_surface(&self.qh);
        if self.drag_icon_pool.is_none() {
            self.drag_icon_pool = SlotPool::new(72 * 72 * 4, &self.shm).ok();
        }
        let mut has_icon_buf = false;
        if let Some(pool) = &mut self.drag_icon_pool {
            if let Ok((buf, canvas)) = pool.create_buffer(72, 72, 72 * 4, wl_shm::Format::Argb8888) {
                paint_drag_icon(canvas, 72, 72, thumb.as_deref());
                let _ = buf.attach_to(&icon_surf);
                icon_surf.damage_buffer(0, 0, 72, 72);
                icon_surf.commit();
                has_icon_buf = true;
            }
        }

        dev.start_drag(
            Some(&src),
            origin_surface,
            has_icon_buf.then_some(&icon_surf),
            serial,
        );
        if has_icon_buf {
            self.drag_icon_surface = Some(icon_surf);
        } else {
            icon_surf.destroy();
        }
        self.active_drag_source = Some(src);
        let _ = self.conn.flush();
    }
}

fn paint_drag_icon(canvas: &mut [u8], w: u32, h: u32, thumb: Option<&Bitmap>) {
    canvas.fill(0);
    let pad = 4i32;
    let iw = (w as i32) - pad * 2;
    let ih = (h as i32) - pad * 2;
    let radius = 12.0f32;

    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let idx = ((y as usize) * (w as usize) + (x as usize)) * 4;
            let lx = x - pad;
            let ly = y - pad;
            if lx < 0 || ly < 0 || lx >= iw || ly >= ih {
                continue;
            }
            // Rounded rectangle SDF coverage
            let cx = (lx as f32 + 0.5) - (iw as f32 * 0.5);
            let cy = (ly as f32 + 0.5) - (ih as f32 * 0.5);
            let qx = cx.abs() - (iw as f32 * 0.5 - radius);
            let qy = cy.abs() - (ih as f32 * 0.5 - radius);
            let dist = (qx.max(0.0).hypot(qy.max(0.0))) + qx.min(0.0).max(qy.min(0.0)) - radius;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }

            let (mut b, mut g, mut r, mut a) = if let Some(bmp) = thumb.filter(|b| b.w > 0 && b.h > 0) {
                let sx = ((lx as u32 * bmp.w) / (iw as u32)).min(bmp.w - 1) as usize;
                let sy = ((ly as u32 * bmp.h) / (ih as u32)).min(bmp.h - 1) as usize;
                let si = (sy * (bmp.w as usize) + sx) * 4;
                if si + 3 < bmp.bgra.len() {
                    (bmp.bgra[si], bmp.bgra[si + 1], bmp.bgra[si + 2], bmp.bgra[si + 3])
                } else {
                    (0xf7, 0xa2, 0x7a, 0xe8)
                }
            } else {
                (0xf7, 0xa2, 0x7a, 0xd8)
            };

            // Crisp 1.5px white-tinted glass border
            if dist > -1.5 {
                let t = ((dist + 1.5) / 1.5).clamp(0.0, 1.0) * 0.55;
                b = (b as f32 * (1.0 - t) + 255.0 * t) as u8;
                g = (g as f32 * (1.0 - t) + 255.0 * t) as u8;
                r = (r as f32 * (1.0 - t) + 255.0 * t) as u8;
                a = a.max(220);
            }

            let af = cov * 0.94;
            canvas[idx] = (b as f32 * af) as u8;
            canvas[idx + 1] = (g as f32 * af) as u8;
            canvas[idx + 2] = (r as f32 * af) as u8;
            canvas[idx + 3] = (a as f32 * af) as u8;
        }
    }
}

fn make_pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return None;
    }
    unsafe { Some((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))) }
}

fn spawn_pipe_reader(read_fd: OwnedFd, max_bytes: usize, on_done: impl FnOnce(Vec<u8>) + Send + 'static) {
    smooth_platform::util::thread("wayland-pipe-read", move || {
        let mut file = std::fs::File::from(read_fd);
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16384];
        while buf.len() < max_bytes {
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        on_done(buf);
    });
}

fn spawn_pipe_writer(fd: OwnedFd, payload: MimePayload, mime: String) {
    smooth_platform::util::thread("wayland-pipe-write", move || {
        let mut file = std::fs::File::from(fd);
        if let Some((_, bytes)) = payload.iter().find(|(m, _)| *m == mime) {
            let _ = file.write_all(bytes);
        }
    });
}

fn pick_clipboard_mime(mimes: &[String]) -> Option<String> {
    if mimes.iter().any(|m| m == "x-kde-passwordManagerHint" || m == OWN_CLIP_MIME) {
        return None;
    }
    // Prefer `image/png` when an image/screenshot was copied; otherwise `text/uri-list` or UTF-8 text.
    for pref in [
        "image/png",
        "text/uri-list",
        "image/jpeg",
        "image/webp",
        "text/plain;charset=utf-8",
        "UTF8_STRING",
        "text/plain",
        "STRING",
    ] {
        if mimes.iter().any(|m| m == pref) {
            return Some(pref.to_string());
        }
    }
    None
}

fn pick_drop_mime(mimes: &[String]) -> Option<String> {
    for pref in [
        "text/uri-list",
        "image/png",
        "image/jpeg",
        "image/webp",
        "text/plain;charset=utf-8",
        "UTF8_STRING",
        "text/plain",
    ] {
        if mimes.iter().any(|m| m == pref) {
            return Some(pref.to_string());
        }
    }
    None
}

// `zwlr_data_control_v1` pure-Rust Wayland clipboard protocol handlers
impl Dispatch<zwlr_data_control_manager_v1::ZwlrDataControlManagerV1, ()> for WaylandRuntime {
    fn event(
        _: &mut Self,
        _: &zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
        _: zwlr_data_control_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_data_control_offer_v1::ZwlrDataControlOfferV1, ()> for WaylandRuntime {
    fn event(
        state: &mut Self,
        offer: &zwlr_data_control_offer_v1::ZwlrDataControlOfferV1,
        event: zwlr_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.dc_offers.entry(offer.clone()).or_default().push(mime_type);
        }
    }
}

impl Dispatch<zwlr_data_control_device_v1::ZwlrDataControlDeviceV1, ()> for WaylandRuntime {
    fn event(
        state: &mut Self,
        _: &zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _: &(),
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_device_v1::Event::DataOffer { id } => {
                state.dc_offers.insert(id, Vec::new());
            }
            zwlr_data_control_device_v1::Event::Selection { id } => {
                let Some(offer) = id else {
                    for (old, _) in state.dc_offers.drain() {
                        old.destroy();
                    }
                    return;
                };
                let mimes = state.dc_offers.remove(&offer).unwrap_or_default();
                for (old, _) in state.dc_offers.drain() {
                    old.destroy();
                }
                let Some(chosen) = pick_clipboard_mime(&mimes) else {
                    offer.destroy();
                    return;
                };
                let Some((read_fd, write_fd)) = make_pipe() else {
                    offer.destroy();
                    return;
                };
                offer.receive(chosen.clone(), write_fd.as_fd());
                drop(write_fd);
                let _ = conn.flush();
                offer.destroy();

                spawn_pipe_reader(read_fd, 32 * 1024 * 1024, move |bytes| {
                    if bytes.is_empty() {
                        return;
                    }
                    if chosen == "image/png" {
                        clipboard::publish_wayland_clip(Clip::Png(bytes), "screenshot");
                    } else if chosen.starts_with("image/") {
                        if let Ok(px) = smooth_platform::image::decode(&bytes, 0) {
                            clipboard::publish_wayland_clip(Clip::Image(px), "screenshot");
                        }
                    } else if chosen == "text/uri-list" {
                        let files = clipboard::parse_uri_list(&String::from_utf8_lossy(&bytes));
                        if !files.is_empty() {
                            clipboard::publish_wayland_clip(Clip::Files(files), "");
                        }
                    } else {
                        let s = String::from_utf8_lossy(&bytes).into_owned();
                        if !s.trim().is_empty() {
                            clipboard::publish_wayland_clip(Clip::Text(s), "");
                        }
                    }
                });
            }
            zwlr_data_control_device_v1::Event::Finished => {
                if let Some(dev) = state.data_control_device.take() {
                    dev.destroy();
                }
                clipboard::set_native_active(false);
            }
            _ => {}
        }
    }

    event_created_child!(
        WaylandRuntime,
        zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
        [
            zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (zwlr_data_control_offer_v1::ZwlrDataControlOfferV1, ()),
        ]
    );
}

impl Dispatch<zwlr_data_control_source_v1::ZwlrDataControlSourceV1, MimePayload> for WaylandRuntime {
    fn event(
        state: &mut Self,
        source: &zwlr_data_control_source_v1::ZwlrDataControlSourceV1,
        event: zwlr_data_control_source_v1::Event,
        payload: &MimePayload,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_source_v1::Event::Send { mime_type, fd } => {
                spawn_pipe_writer(fd, payload.clone(), mime_type);
            }
            zwlr_data_control_source_v1::Event::Cancelled => {
                if state.active_dc_source.as_ref() == Some(source) {
                    state.active_dc_source = None;
                }
                source.destroy();
            }
            _ => {}
        }
    }
}

// `wl_data_device_manager` pure-Rust Wayland drag-and-drop (outgoing & incoming drop zone)
impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for WaylandRuntime {
    fn event(
        _: &mut Self,
        _: &wl_data_device_manager::WlDataDeviceManager,
        _: wl_data_device_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for WaylandRuntime {
    fn event(
        state: &mut Self,
        offer: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            state.dnd_offers.entry(offer.clone()).or_default().push(mime_type);
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for WaylandRuntime {
    fn event(
        state: &mut Self,
        _: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                state.dnd_offers.insert(id, Vec::new());
            }
            wl_data_device::Event::Enter { serial, id, .. } => {
                let Some(offer) = id else {
                    state.current_dnd = None;
                    state.app.set_drop_hover(false);
                    return;
                };
                let chosen = state.dnd_offers.get(&offer).and_then(|m| pick_drop_mime(m));
                offer.accept(serial, chosen.clone());
                if offer.version() >= 3 {
                    let act = if chosen.is_some() {
                        wl_data_device_manager::DndAction::Copy
                    } else {
                        wl_data_device_manager::DndAction::None
                    };
                    offer.set_actions(act, act);
                }
                state.app.set_drop_hover(chosen.is_some());
                state.current_dnd = Some((offer, chosen));
                state.drain_and_refresh();
            }
            wl_data_device::Event::Leave => {
                if let Some((old, _)) = state.current_dnd.take() {
                    state.dnd_offers.remove(&old);
                    old.destroy();
                }
                state.app.set_drop_hover(false);
                state.drain_and_refresh();
            }
            wl_data_device::Event::Drop => {
                state.app.set_drop_hover(false);
                if let Some((offer, chosen)) = state.current_dnd.take() {
                    state.dnd_offers.remove(&offer);
                    if let Some(mime) = chosen {
                        if let Some((read_fd, write_fd)) = make_pipe() {
                            offer.receive(mime.clone(), write_fd.as_fd());
                            drop(write_fd);
                            let _ = conn.flush();
                            if offer.version() >= 3 {
                                offer.finish();
                            }
                            offer.destroy();
                            let link = state.app.link.clone();
                            spawn_pipe_reader(read_fd, 32 * 1024 * 1024, move |bytes| {
                                jobs::handle_wayland_drop(&link, mime, bytes);
                            });
                        } else {
                            offer.destroy();
                        }
                    } else {
                        offer.destroy();
                    }
                }
                state.drain_and_refresh();
            }
            wl_data_device::Event::Selection { id } => {
                // Clean up unused standard `wl_data_device` selection offers (we read selection via `zwlr_data_control_v1`)
                if let Some(offer) = id {
                    state.dnd_offers.remove(&offer);
                    offer.destroy();
                }
            }
            _ => {}
        }
    }

    event_created_child!(
        WaylandRuntime,
        wl_data_device::WlDataDevice,
        [
            wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
        ]
    );
}

impl Dispatch<wl_data_source::WlDataSource, MimePayload> for WaylandRuntime {
    fn event(
        state: &mut Self,
        source: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        payload: &MimePayload,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                spawn_pipe_writer(fd, payload.clone(), mime_type);
            }
            wl_data_source::Event::DndDropPerformed => {
                if let Some(icon) = state.drag_icon_surface.take() {
                    icon.destroy();
                }
            }
            wl_data_source::Event::DndFinished | wl_data_source::Event::Cancelled => {
                if let Some(icon) = state.drag_icon_surface.take() {
                    icon.destroy();
                }
                if state.active_drag_source.as_ref() == Some(source) {
                    state.active_drag_source = None;
                }
                source.destroy();
            }
            _ => {}
        }
    }
}

delegate_compositor!(WaylandRuntime);
delegate_output!(WaylandRuntime);
delegate_shm!(WaylandRuntime);
delegate_seat!(WaylandRuntime);
delegate_pointer!(WaylandRuntime);
delegate_layer!(WaylandRuntime);
delegate_registry!(WaylandRuntime);

impl ProvidesRegistryState for WaylandRuntime {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

fn union_bounds(
    a: Option<(i32, i32, i32, i32)>,
    b: Option<(i32, i32, i32, i32)>,
) -> Option<(i32, i32, i32, i32)> {
    match (a, b) {
        (Some((ax0, ay0, ax1, ay1)), Some((bx0, by0, bx1, by1))) => {
            Some((ax0.min(bx0), ay0.min(by0), ax1.max(bx1), ay1.max(by1)))
        }
        (Some(r), None) | (None, Some(r)) => Some(r),
        (None, None) => None,
    }
}

fn clear_rect_bytes(canvas: &mut [u8], buf_w: u32, buf_h: u32, r: (i32, i32, i32, i32)) {
    let x0 = r.0.clamp(0, buf_w as i32) as usize;
    let y0 = r.1.clamp(0, buf_h as i32) as usize;
    let x1 = r.2.clamp(0, buf_w as i32) as usize;
    let y1 = r.3.clamp(0, buf_h as i32) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = (buf_w as usize) * 4;
    let row_bytes = (x1 - x0) * 4;
    let col_off = x0 * 4;
    for y in y0..y1 {
        let start = y * stride + col_off;
        canvas[start..start + row_bytes].fill(0);
    }
}

fn swap_rb_rect(data: &mut [u8], buf_w: u32, buf_h: u32, r: (i32, i32, i32, i32)) {
    let x0 = r.0.clamp(0, buf_w as i32) as usize;
    let y0 = r.1.clamp(0, buf_h as i32) as usize;
    let x1 = r.2.clamp(0, buf_w as i32) as usize;
    let y1 = r.3.clamp(0, buf_h as i32) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = (buf_w as usize) * 4;
    let row_bytes = (x1 - x0) * 4;
    let col_off = x0 * 4;
    for y in y0..y1 {
        let start = y * stride + col_off;
        for px in data[start..start + row_bytes].chunks_exact_mut(4) {
            px.swap(0, 2);
        }
    }
}

// Re-export `wl_registry` marker so unused import lint stays quiet
#[allow(dead_code)]
type _Reg = wl_registry::WlRegistry;
