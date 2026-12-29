use crate::{
    ACCENT, DIM, Levels, Request, Wireless, Workspace, command,
    display::{Change, Display, Preview},
    focus, request, theme, workspaces,
};
use anyhow::{Result, ensure};
use eframe::egui::{self, Key, RichText, Ui, ViewportCommand};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

struct Settings {
    levels: Levels,
    display: Display,
    preview: Option<Preview>,
    workspaces: Vec<Workspace>,
    wifi: Wireless,
    worker: Option<mpsc::Receiver<Result<Wireless>>>,
    join: Option<(Vec<u8>, bool)>,
    password: String,
    confirm: Option<(String, Request)>,
    message: String,
    refreshed: Instant,
}

pub fn run() -> Result<()> {
    // The password editor must not be included in a core dump.
    ensure!(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } == 0);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("settings")
            .with_inner_size([760., 680.])
            .with_min_inner_size([420., 320.]),
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native(
        "Settings",
        options,
        Box::new(|cc| {
            let gpu = cc.wgpu_render_state.as_ref().unwrap().adapter.get_info();
            if gpu.backend != wgpu::Backend::Vulkan || gpu.device_type == wgpu::DeviceType::Cpu {
                return Err("Vulkan GPU required".into());
            }
            theme(&cc.egui_ctx)?;
            let mut levels = Levels::default();
            levels.power()?;
            levels.audio()?;
            Ok(Box::new(Settings {
                levels,
                display: Display::read()?,
                preview: None,
                workspaces: workspaces()?,
                wifi: request(Request::Status).unwrap_or_default(),
                worker: None,
                join: None,
                password: String::new(),
                confirm: None,
                message: String::new(),
                refreshed: Instant::now(),
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

fn pressed(ui: &Ui, key: Key) -> bool {
    ui.input(|i| i.key_pressed(key))
}

fn button(ui: &mut Ui, label: &str, key: Key) -> bool {
    ui.button(label).clicked() || pressed(ui, key)
}

fn section(ui: &mut Ui, heading: &str) {
    ui.add_space(5.);
    ui.separator();
    ui.label(RichText::new(heading).strong().color(ACCENT));
}

impl Settings {
    fn refresh(&mut self) -> Result<()> {
        self.refreshed = Instant::now();
        self.display = Display::read()?;
        self.workspaces = workspaces()?;
        self.levels.power()?;
        self.levels.audio()?;
        Ok(())
    }

    fn devices(&mut self, ui: &mut Ui) -> Result<()> {
        section(ui, "Sound & brightness");
        let levels = &mut self.levels;
        ui.horizontal_wrapped(|ui| -> Result<()> {
            ui.label(levels.volume_label());
            let mut volume = levels.volume;
            if button(ui, "−  F5", Key::F5) {
                volume = volume.saturating_sub(5);
            }
            if button(ui, "+  F6", Key::F6) {
                volume = (volume + 5).min(100);
            }
            if volume != levels.volume {
                command("/usr/bin/audio", &[&volume.to_string()])?;
                levels.audio()?;
            }
            if button(
                ui,
                if levels.muted {
                    "Unmute  F3"
                } else {
                    "Mute  F3"
                },
                Key::F3,
            ) {
                command(
                    "/usr/bin/audio",
                    &[if levels.muted { "unmute" } else { "mute" }],
                )?;
                levels.audio()?;
            }
            Ok(())
        })
        .inner?;
        ui.horizontal_wrapped(|ui| -> Result<()> {
            ui.label(format!("Brightness {}%", levels.brightness));
            let mut value = levels.brightness;
            if button(ui, "−  F7", Key::F7) {
                value = value.saturating_sub(5).max(1);
            }
            if button(ui, "+  F8", Key::F8) {
                value = (value + 5).min(100);
            }
            if value != levels.brightness {
                command("/usr/bin/power", &["brightness", &value.to_string()])?;
                levels.power()?;
            }
            Ok(())
        })
        .inner?;
        section(ui, "Power");
        ui.label(&levels.battery);
        ui.horizontal_wrapped(|ui| -> Result<()> {
            let choices = ["performance", "balanced", "powersave"];
            let cycle = pressed(ui, Key::F4);
            let next = (choices.iter().position(|s| *s == levels.mode).unwrap_or(0) + 1) % 3;
            for (index, name) in choices.iter().enumerate() {
                if ui.selectable_label(levels.mode == *name, *name).clicked()
                    || (cycle && index == next)
                {
                    request(match index {
                        0 => Request::Performance,
                        1 => Request::Balanced,
                        _ => Request::Powersave,
                    })?;
                    levels.power()?;
                }
            }
            ui.colored_label(DIM, "Cycle  F4");
            Ok(())
        })
        .inner?;
        section(ui, "Display  ·  eDP-1");
        let display = &self.display;
        let mut change = None;
        ui.horizontal_wrapped(|ui| {
            for &mode in &display.modes {
                if ui
                    .selectable_label(display.current == mode, mode.label())
                    .clicked()
                    && mode != display.current
                {
                    change = Some(Change::Mode(mode));
                }
            }
            if display.modes.len() > 1 {
                ui.colored_label(DIM, "Next mode  F9");
                if pressed(ui, Key::F9) {
                    let current = display
                        .modes
                        .iter()
                        .position(|m| m == &display.current)
                        .unwrap_or(0);
                    change = Some(Change::Mode(
                        display.modes[(current + 1) % display.modes.len()],
                    ));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Scale");
            for scale in [1., 1.25, 1.5, 1.75, 2., 2.25, 2.5] {
                if ui
                    .selectable_label(display.scale == scale, format!("{:.0}%", scale * 100.))
                    .clicked()
                    && display.scale != scale
                {
                    change = Some(Change::Scale(scale));
                }
            }
            ui.colored_label(DIM, "Next  F10");
            if pressed(ui, Key::F10) {
                change = Some(Change::Scale(if display.scale >= 2.5 {
                    1.
                } else {
                    display.scale + 0.25
                }));
            }
        });
        if let Some(change) = change {
            self.preview = Some(Preview::start(change)?);
            ui.ctx().request_repaint();
        }
        Ok(())
    }

    fn start(&mut self, ui: &Ui, req: Request) {
        let ctx = ui.ctx().clone();
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        self.message = match req {
            Request::Scan => "Scanning…",
            Request::Disconnect => "Disconnecting…",
            Request::Forget { .. } => "Forgetting…",
            _ => "Connecting…",
        }
        .into();
        thread::spawn(move || {
            let _ = tx.send(request(req));
            ctx.request_repaint();
        });
    }

    fn network(&mut self, ui: &mut Ui) {
        section(ui, "Wi-Fi");
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(self.wifi.current().unwrap_or("Disconnected"));
            if button(ui, "Scan  F1", Key::F1) {
                action = Some(Request::Scan);
            }
            if let Some(id) = self.wifi.connected {
                if button(ui, "Connect again  F2", Key::F2) {
                    action = Some(Request::Connect(id));
                }
                if ui.button("Disconnect").clicked() {
                    self.confirm = Some(("Disconnect Wi-Fi".into(), Request::Disconnect));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(DIM, "Known");
            for (id, name) in &self.wifi.known {
                if ui
                    .selectable_label(self.wifi.connected == Some(*id), name)
                    .clicked()
                {
                    action = Some(Request::Connect(*id));
                }
                if let Some((_, tag)) = self.wifi.removable.iter().find(|(n, _)| n == id)
                    && ui.small_button("Forget").clicked()
                {
                    let verb = if self.wifi.connected == Some(*id) {
                        "Disconnect and forget"
                    } else {
                        "Forget"
                    };
                    self.confirm = Some((
                        format!("{verb} {name}"),
                        Request::Forget {
                            id: *id,
                            profile: tag.clone(),
                        },
                    ));
                }
            }
        });
        if !self.wifi.nearby.is_empty() {
            ui.colored_label(DIM, "Nearby");
            for (ssid, secure) in &self.wifi.nearby {
                let name = String::from_utf8_lossy(ssid);
                let kind = if *secure { "WPA-PSK" } else { "Open" };
                if ui.button(format!("{name}     {kind}")).clicked() {
                    self.join = Some((ssid.clone(), *secure));
                }
            }
        }
        if let Some(req) = action {
            self.start(ui, req);
        }
    }

    fn contents(&mut self, ui: &mut Ui) -> Result<()> {
        if let Some(preview) = self.preview.as_ref() {
            let left = preview.deadline.saturating_duration_since(Instant::now());
            ui.heading("Keep these display settings?");
            ui.label(format!("Restoring in {} seconds", left.as_secs() + 1));
            let keep = button(ui, "Keep  K", Key::K) && !left.is_zero();
            if keep || left.is_zero() || button(ui, "Revert  Esc", Key::Escape) {
                self.preview.take().unwrap().finish(keep)?;
                self.refresh()?;
                self.message = if keep {
                    "Display settings kept"
                } else {
                    "Previous display settings restored"
                }
                .into();
                ui.ctx().request_repaint();
            } else {
                ui.ctx()
                    .request_repaint_after(left.min(Duration::from_secs(1)));
            }
            return Ok(());
        }
        if let Some((label, _)) = &self.confirm {
            ui.heading(format!("{label}?"));
            if ui.button("Confirm").clicked() {
                let (_, req) = self.confirm.take().unwrap();
                if matches!(req, Request::Disconnect | Request::Forget { .. }) {
                    self.start(ui, req);
                } else {
                    request(req)?;
                }
            } else if button(ui, "Cancel  Esc", Key::Escape) {
                self.confirm = None;
            }
            return Ok(());
        }
        if let Some((ssid, secure)) = &self.join {
            ui.heading(format!("Connect to {}", String::from_utf8_lossy(ssid)));
            if *secure {
                ui.label("Wi-Fi password");
                ui.add(
                    egui::TextEdit::singleline(&mut self.password)
                        .password(true)
                        .char_limit(64),
                )
                .request_focus();
            } else {
                ui.label("This network is open.");
            }
            let valid = !secure
                || (8..=63).contains(&self.password.len())
                || (self.password.len() == 64
                    && self.password.bytes().all(|c| c.is_ascii_hexdigit()));
            if ui
                .add_enabled(valid, egui::Button::new("Connect"))
                .clicked()
                || (valid && pressed(ui, Key::Enter))
            {
                let password = secure.then(|| std::mem::take(&mut self.password));
                let req = Request::Join {
                    ssid: ssid.clone(),
                    password,
                };
                self.join = None;
                self.start(ui, req);
            } else if button(ui, "Cancel  Esc", Key::Escape) {
                self.password = String::new();
                self.join = None;
            }
            return Ok(());
        }
        if pressed(ui, Key::Escape) {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        if let Some(worker) = &self.worker {
            if let Ok(result) = worker.try_recv() {
                self.worker = None;
                if let Err(error) = result {
                    self.wifi = request(Request::Status).unwrap_or_default();
                    return Err(error);
                }
                let wifi = result?;
                self.message = if self.message == "Scanning…" {
                    format!("Found {} networks", wifi.nearby.len())
                } else if self.message == "Forgetting…" {
                    "Network forgotten".into()
                } else if wifi.connected.is_some() {
                    "Connected".into()
                } else {
                    "Disconnected".into()
                };
                self.wifi = wifi;
                ui.ctx().send_viewport_cmd(ViewportCommand::Title(format!(
                    "Settings · {}",
                    self.message
                )));
            } else {
                ui.spinner();
                return Ok(());
            }
        }
        if self.refreshed.elapsed() >= Duration::from_secs(30) {
            self.refresh()?;
        }
        ui.ctx().request_repaint_after(Duration::from_secs(30));
        ui.horizontal_wrapped(|ui| -> Result<()> {
            ui.label("Workspace");
            for workspace in &self.workspaces {
                let label = workspace.idx.to_string();
                if ui.selectable_label(workspace.is_focused, &label).clicked()
                    || Key::from_name(&label).is_some_and(|k| pressed(ui, k))
                {
                    focus(workspace.idx)?;
                }
            }
            Ok(())
        })
        .inner?;
        self.devices(ui)?;
        section(ui, "Session");
        ui.horizontal_wrapped(|ui| {
            for (label, request) in [
                ("Suspend", Request::Suspend),
                ("Restart", Request::Reboot),
                ("Power off", Request::PowerOff),
            ] {
                if ui.button(label).clicked() {
                    self.confirm = Some((label.into(), request));
                }
            }
        });
        self.network(ui);
        Ok(())
    }
}

impl eframe::App for Settings {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Settings");
            ui.colored_label(DIM, &self.message);
            egui::ScrollArea::vertical().show(ui, |ui| {
                if let Err(e) = self.contents(ui) {
                    self.message = e.to_string();
                    ui.ctx().request_repaint();
                }
            });
        });
    }
}
