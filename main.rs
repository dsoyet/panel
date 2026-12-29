mod bar;
mod display;
mod protocol;
mod settings;

use anyhow::{Context, Result, bail, ensure};
use eframe::egui::{self, Color32, FontFamily};
use protocol::{Request, Wireless};
use serde::Deserialize;
use serde_json::Value;
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    process::Command,
    time::Duration,
};

const ACCENT: Color32 = Color32::from_rgb(109, 220, 198);
const DIM: Color32 = Color32::from_rgb(170, 185, 205);
const BACKGROUND: Color32 = Color32::from_rgb(23, 29, 39);

fn theme(ctx: &egui::Context) -> Result<()> {
    let mut fonts = egui::FontDefinitions::empty();
    for (name, path) in [
        ("Sans", "/usr/share/fonts/dejavu/DejaVuSans.ttf"),
        ("Mono", "/usr/share/fonts/dejavu/DejaVuSansMono.ttf"),
        ("Noto", "/usr/share/fonts/noto/NotoSansSC-VF.ttf"),
    ] {
        fonts.font_data.insert(
            name.into(),
            egui::FontData::from_owned(fs::read(path)?).into(),
        );
    }
    fonts
        .families
        .insert(FontFamily::Proportional, vec!["Sans".into(), "Noto".into()]);
    fonts
        .families
        .insert(FontFamily::Monospace, vec!["Mono".into(), "Noto".into()]);
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.global_style_mut(|style| {
        style.visuals.panel_fill = BACKGROUND;
        style.visuals.override_text_color = Some(Color32::from_rgb(229, 234, 245));
        style.spacing.item_spacing = egui::vec2(10., 7.);
        style.spacing.interact_size.y = 27.;
    });
    Ok(())
}

fn request(req: Request) -> Result<Wireless> {
    let mut socket = UnixStream::connect("/run/panel.sock")?;
    let timeout = if matches!(req, Request::Status) {
        3
    } else {
        25
    };
    socket.set_read_timeout(Some(Duration::from_secs(timeout)))?;
    serde_json::to_writer(&mut socket, &req)?;
    socket.shutdown(Shutdown::Write)?;
    serde_json::from_reader::<_, Option<Wireless>>(socket)?
        .context("Action failed or was inhibited")
}

fn niri_stream(req: &Value) -> Result<(BufReader<UnixStream>, Value)> {
    let mut socket = UnixStream::connect(env::var_os("NIRI_SOCKET").context("Niri is required")?)?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    serde_json::to_writer(&mut socket, req)?;
    socket.write_all(b"\n")?;
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let response: Value = serde_json::from_str(&line)?;
    let result = response.get("Ok").context("Niri rejected the request")?;
    Ok((reader, result.clone()))
}

fn niri(name: &str, field: &str) -> Result<Value> {
    Ok(niri_stream(&Value::from(name))?.1[field].take())
}

#[derive(Deserialize)]
struct Workspace {
    idx: u32,
    is_focused: bool,
}

fn workspaces() -> Result<Vec<Workspace>> {
    let mut all: Vec<Workspace> = serde_json::from_value(niri("Workspaces", "Workspaces")?)?;
    all.sort_by_key(|w| w.idx);
    Ok(all)
}

fn focus(idx: u32) -> Result<()> {
    niri_stream(&serde_json::json!({"Action":{"FocusWorkspace":{"reference":{"Index":idx}}}}))?;
    Ok(())
}

fn command(program: &str, args: &[&str]) -> Result<String> {
    let result = Command::new(program).args(args).output()?;
    ensure!(result.status.success(), "{program} failed");
    Ok(String::from_utf8(result.stdout)?)
}

#[derive(Default)]
struct Levels {
    battery: String,
    mode: String,
    brightness: u8,
    volume: u8,
    muted: bool,
}

impl Levels {
    fn power(&mut self) -> Result<()> {
        let status = command("/usr/bin/power", &["status"])?;
        let field = |name: &str| {
            status
                .lines()
                .find_map(|line| line.strip_prefix(name))
                .context("power status")
        };
        let ac = if field("AC: ")? == "online" {
            "AC"
        } else {
            "BAT"
        };
        let charge = field("BAT0: ")?.split(',').next().unwrap_or_default();
        self.battery = format!("{ac} {charge}");
        self.mode = field("Mode: ")?
            .split_whitespace()
            .next()
            .context("power mode")?
            .to_owned();
        self.brightness = field("Brightness: ")?
            .split('%')
            .next()
            .context("brightness")?
            .parse()?;
        Ok(())
    }

    fn audio(&mut self) -> Result<()> {
        let status = command("/usr/bin/audio", &["status"])?;
        let (value, state) = status
            .trim()
            .strip_prefix("Volume ")
            .and_then(|s| s.split_once("%, "))
            .context("audio status")?;
        self.volume = value.parse()?;
        self.muted = state == "muted";
        Ok(())
    }

    fn volume_label(&self) -> String {
        format!(
            "{} {}%",
            if self.muted { "Muted" } else { "Vol" },
            self.volume
        )
    }
}

fn main() -> Result<()> {
    ensure!(
        unsafe { libc::geteuid() } == 1000,
        "Start panel in the desktop session"
    );
    match env::args().nth(1).as_deref() {
        None => bar::run(),
        Some("settings") => settings::run(),
        Some("--display-guard") => display::guard(),
        _ => bail!("Usage: panel [settings]"),
    }
}

impl Wireless {
    pub fn current(&self) -> Option<&str> {
        self.known
            .iter()
            .find(|n| Some(n.0) == self.connected)
            .map(|n| n.1.as_str())
    }
}
