use crate::{
    ACCENT, BACKGROUND, DIM, Levels, Request, Workspace, focus, niri, niri_stream, request, theme,
    workspaces,
};
use anyhow::{Context, Result, bail, ensure};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, pos2, vec2};
use egui_wgpu::{Renderer, ScreenDescriptor};
use raw_window_handle::{WaylandDisplayHandle, WaylandWindowHandle};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read},
    os::{
        fd::{AsFd, AsRawFd, FromRawFd},
        unix::net::UnixDatagram,
    },
    ptr::NonNull,
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_compositor, wl_pointer, wl_registry, wl_seat, wl_surface},
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1 as cursor, wp_cursor_shape_manager_v1 as cursors,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1 as shell, zwlr_layer_surface_v1 as layer,
};

const HEIGHT: u32 = 34;
const STEP: f32 = 33.;

#[derive(Default)]
struct Bar {
    width: u32,
    scale: u32,
    closed: bool,
    dirty: bool,
    cursor: Option<cursor::WpCursorShapeDeviceV1>,
    pointer: f32,
    spaces: Vec<Workspace>,
    title: String,
    wifi: String,
    levels: Levels,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Bar {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Bar: ignore shell::ZwlrLayerShellV1);
delegate_noop!(Bar: ignore wl_compositor::WlCompositor);
delegate_noop!(Bar: ignore wl_seat::WlSeat);
delegate_noop!(Bar: ignore cursors::WpCursorShapeManagerV1);
delegate_noop!(Bar: ignore cursor::WpCursorShapeDeviceV1);

impl Dispatch<layer::ZwlrLayerSurfaceV1, ()> for Bar {
    fn event(
        bar: &mut Self,
        surface: &layer::ZwlrLayerSurfaceV1,
        event: layer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            layer::Event::Configure { serial, width, .. } => {
                surface.ack_configure(serial);
                bar.width = width;
                bar.dirty = true;
            }
            layer::Event::Closed => bar.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for Bar {
    fn event(
        bar: &mut Self,
        surface: &wl_surface::WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_surface::Event::PreferredBufferScale { factor } = event {
            surface.set_buffer_scale(factor);
            bar.scale = factor as u32;
            bar.dirty = true;
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Bar {
    fn event(
        bar: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial, surface_x, ..
            } => {
                bar.pointer = surface_x as f32;
                if let Some(cursor) = &bar.cursor {
                    cursor.set_shape(serial, cursor::Shape::Pointer);
                }
            }
            wl_pointer::Event::Motion { surface_x, .. } => bar.pointer = surface_x as f32,
            wl_pointer::Event::Button {
                button: 0x110,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => {
                let index = ((bar.pointer - 7.) / STEP).floor() as usize;
                let result = if let Some(space) = bar.spaces.get(index) {
                    focus(space.idx)
                } else {
                    niri_stream(
                        &json!({"Action":{"Spawn":{"command":["/usr/bin/panel","settings"]}}}),
                    )
                    .map(|_| ())
                };
                if let Err(e) = result {
                    eprintln!("Panel action: {e}");
                }
            }
            _ => {}
        }
    }
}

fn clock() -> String {
    let mut time = std::mem::MaybeUninit::uninit();
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    if unsafe { libc::localtime_r(&now, time.as_mut_ptr()) }.is_null() {
        return String::new();
    }
    let t = unsafe { time.assume_init() };
    format!(
        "{}-{:02}-{:02}   {:02}:{:02}",
        t.tm_year + 1900,
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min
    )
}

impl Bar {
    fn workspace(&mut self) -> Result<()> {
        self.spaces = workspaces()?;
        let window = niri("FocusedWindow", "FocusedWindow")?;
        self.title = window["title"]
            .as_str()
            .or_else(|| window["app_id"].as_str())
            .unwrap_or("Desktop")
            .chars()
            .filter(|c| !c.is_control())
            .take(160)
            .collect();
        self.dirty = true;
        Ok(())
    }

    fn refresh(&mut self) {
        self.wifi = match request(Request::Status) {
            Ok(w) => w
                .current()
                .unwrap_or("Offline")
                .chars()
                .filter(|c| !c.is_control())
                .take(20)
                .collect(),
            Err(_) => "Unavailable".into(),
        };
        if self.levels.power().is_err() {
            self.levels.mode = "Power unavailable".into();
        }
        if let Err(e) = self.levels.audio() {
            eprintln!("Audio: {e}");
        }
        self.dirty = true;
    }

    fn paint(&self, ui: &egui::Ui) {
        let p = ui.painter();
        let rect = ui.max_rect();
        p.rect_filled(rect, 0., BACKGROUND);
        let mut x = 7.;
        let y = HEIGHT as f32 / 2.;
        for w in &self.spaces {
            let center = pos2(x + STEP / 2., y);
            if w.is_focused {
                p.rect_filled(Rect::from_center_size(center, vec2(28., 24.)), 5., ACCENT);
            }
            p.text(
                center,
                Align2::CENTER_CENTER,
                w.idx,
                FontId::monospace(14.),
                if w.is_focused { BACKGROUND } else { DIM },
            );
            x += STEP;
        }
        let mut right = self.width as f32 - 14.;
        for (label, color) in [
            (clock(), Color32::WHITE),
            (self.levels.mode.clone(), ACCENT),
            (self.levels.volume_label(), DIM),
            (self.levels.battery.clone(), DIM),
            (format!("Wi-Fi  {}", self.wifi), DIM),
        ] {
            let region = p.text(
                pos2(right, y),
                Align2::RIGHT_CENTER,
                label,
                FontId::proportional(13.5),
                color,
            );
            right = region.left() - 22.;
        }
        if right > x + 14. {
            p.with_clip_rect(Rect::from_min_max(pos2(x, 0.), pos2(right, HEIGHT as f32)))
                .text(
                    pos2(x + 12., y),
                    Align2::LEFT_CENTER,
                    &self.title,
                    FontId::proportional(13.5),
                    Color32::WHITE,
                );
        }
    }
}

struct Graphics<'a> {
    ctx: egui::Context,
    surface: wgpu::Surface<'a>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
}

impl<'a> Graphics<'a> {
    async fn new(conn: &'a Connection, window: &'a wl_surface::WlSurface) -> Result<Self> {
        let display =
            NonNull::new(conn.backend().display_ptr().cast()).context("Wayland display")?;
        let handle = NonNull::new(window.id().as_ptr().cast()).context("Wayland layer surface")?;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        // The caller keeps both Wayland objects alive through the last presentation.
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(WaylandDisplayHandle::new(display).into()),
                raw_window_handle: WaylandWindowHandle::new(handle).into(),
            })?
        };
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await?;
        let info = adapter.get_info();
        ensure!(
            info.backend == wgpu::Backend::Vulkan && info.device_type != wgpu::DeviceType::Cpu,
            "Vulkan GPU required"
        );
        let (device, queue) = adapter.request_device(&Default::default()).await?;
        let mut config = surface
            .get_default_config(&adapter, 1, 1)
            .context("Vulkan configuration")?;
        config.format = surface
            .get_capabilities(&adapter)
            .formats
            .into_iter()
            .find(|fmt| {
                matches!(
                    fmt,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .context("Vulkan format")?;
        let renderer = Renderer::new(&device, config.format, Default::default());
        let ctx = egui::Context::default();
        theme(&ctx)?;
        Ok(Self {
            ctx,
            surface,
            config,
            device,
            queue,
            renderer,
        })
    }

    fn draw(&mut self, bar: &Bar) -> Result<()> {
        let width = bar.width * bar.scale;
        let height = HEIGHT * bar.scale;
        if (width, height) != (self.config.width, self.config.height) {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
        use wgpu::CurrentSurfaceTexture::*;
        let frame = match self.surface.get_current_texture() {
            Success(frame) | Suboptimal(frame) => frame,
            Outdated | Lost | Timeout => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            Occluded => return Ok(()),
            Validation => bail!("Panel swapchain validation failed"),
        };
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(bar.width as f32, HEIGHT as f32),
            )),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(bar.scale as f32);
        let output = self.ctx.run_ui(input, |ui| bar.paint(ui));
        let jobs = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let screen = ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point: output.pixels_per_point,
        };
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                self.renderer
                    .update_texture(&self.device, &self.queue, *id, delta);
            }
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let buffers =
            self.renderer
                .update_buffers(&self.device, &self.queue, &mut encoder, &jobs, &screen);
        let view = frame.texture.create_view(&Default::default());
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            })
            .forget_lifetime();
        self.renderer.render(&mut pass, &jobs, &screen);
        drop(pass);
        self.queue
            .submit(buffers.into_iter().chain([encoder.finish()]));
        self.queue.present(frame);
        for id in &output.textures_delta.free {
            self.renderer.free_texture(id);
        }
        Ok(())
    }
}

// Listen for hardware mixer changes without repeatedly starting audio status.
#[link(name = "asound")]
unsafe extern "C" {
    fn snd_ctl_open(handle: *mut *mut libc::c_void, name: *const libc::c_char, mode: i32) -> i32;
    fn snd_ctl_close(handle: *mut libc::c_void) -> i32;
    fn snd_ctl_subscribe_events(handle: *mut libc::c_void, subscribe: i32) -> i32;
    fn snd_ctl_event_malloc(event: *mut *mut libc::c_void) -> i32;
    fn snd_ctl_event_free(event: *mut libc::c_void);
    fn snd_ctl_read(handle: *mut libc::c_void, event: *mut libc::c_void) -> i32;
}

fn mixer(notify: UnixDatagram) {
    let mut ctl = std::ptr::null_mut();
    let mut event = std::ptr::null_mut();
    // The ALSA handles are initialized, used and released only on this thread.
    unsafe {
        if snd_ctl_open(&mut ctl, c"default".as_ptr(), 0) < 0 {
            return;
        }
        if snd_ctl_subscribe_events(ctl, 1) == 0 && snd_ctl_event_malloc(&mut event) == 0 {
            while snd_ctl_read(ctl, event) > 0 {
                if notify.send(b"a").is_err() {
                    break;
                }
            }
            snd_ctl_event_free(event);
        }
        snd_ctl_close(ctl);
    }
}

fn watch() -> Result<(UnixDatagram, std::fs::File)> {
    let (rx, tx) = UnixDatagram::pair()?;
    rx.set_nonblocking(true)?;
    let audio = tx.try_clone()?;
    thread::spawn(|| mixer(audio));
    let (events, _) = niri_stream(&Value::from("EventStream"))?;
    events.get_ref().set_read_timeout(None)?;
    thread::spawn(move || {
        for line in events.lines().map_while(Result::ok) {
            if [
                "WorkspacesChanged",
                "WorkspaceActivated",
                "WindowOpenedOrChanged",
                "WindowFocusChanged",
                "WindowClosed",
            ]
            .iter()
            .any(|key| line.starts_with(&format!("{{\"{key}\"")))
                && tx.send(b"w").is_err()
            {
                return;
            }
        }
        let _ = tx.send(b"x");
    });
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    ensure!(fd >= 0, "inotify failed");
    let changes = unsafe { std::fs::File::from_raw_fd(fd) };
    for path in [c"/run/systemd/netif/links", c"/var/lib/power"] {
        unsafe {
            libc::inotify_add_watch(
                fd,
                path.as_ptr(),
                libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE | libc::IN_DELETE,
            )
        };
    }
    Ok((rx, changes))
}

pub fn run() -> Result<()> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Bar>(&conn)?;
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 6..=6, ())?;
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=8, ())?;
    let pointer = seat.get_pointer(&qh, ());
    let manager: Option<cursors::WpCursorShapeManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let shell: shell::ZwlrLayerShellV1 = globals.bind(&qh, 1..=4, ())?;
    let surface = compositor.create_surface(&qh, ());
    let layer = shell.get_layer_surface(&surface, None, shell::Layer::Top, "panel".into(), &qh, ());
    layer.set_anchor(layer::Anchor::Top | layer::Anchor::Left | layer::Anchor::Right);
    layer.set_size(0, HEIGHT);
    layer.set_exclusive_zone(HEIGHT as i32);
    surface.commit();
    let mut bar = Bar {
        scale: 1,
        cursor: manager.map(|m| m.get_pointer(&pointer, &qh, ())),
        ..Default::default()
    };
    let (rx, mut changes) = watch()?;
    bar.workspace()?;
    bar.refresh();
    let mut graphics = pollster::block_on(Graphics::new(&conn, &surface))?;
    loop {
        queue.dispatch_pending(&mut bar)?;
        if bar.closed {
            break;
        }
        if bar.dirty && bar.width > 0 {
            graphics.draw(&bar)?;
            bar.dirty = false;
        }
        conn.flush()?;
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let mut fds = [
            conn.as_fd().as_raw_fd(),
            rx.as_raw_fd(),
            changes.as_raw_fd(),
        ]
        .map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let wait = (60_000 - now % 60_000) as i32;
        let count = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, wait) };
        if count < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.into());
        }
        if fds[0].revents != 0 {
            guard.read()?;
        } else {
            drop(guard);
        }
        if count == 0 || fds[2].revents != 0 {
            let mut buf = [0; 4096];
            while changes.read(&mut buf).is_ok() {}
            bar.refresh();
        }
        if fds[1].revents != 0 {
            let mut buf = [0u8];
            let (mut workspace, mut volume) = (false, false);
            while rx.recv(&mut buf).is_ok() {
                match buf[0] {
                    b'w' => workspace = true,
                    b'a' => volume = true,
                    _ => return Ok(()),
                }
            }
            if workspace {
                bar.workspace()?;
            }
            if volume {
                let _ = bar.levels.audio();
                bar.dirty = true;
            }
        }
    }
    Ok(())
}
