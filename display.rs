//! Keep rollback independent of the UI and its Vulkan swapchain.
use crate::{niri, niri_stream};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    env,
    fs::File,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const OUTPUT: &str = "eDP-1";
const TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq)]
pub struct Mode {
    pub width: u16,
    pub height: u16,
    pub refresh_rate: u32,
}

impl Mode {
    pub fn label(self) -> String {
        format!(
            "{} × {}   {:.3} Hz",
            self.width,
            self.height,
            self.refresh_rate as f64 / 1000.
        )
    }
}

pub struct Display {
    pub modes: Vec<Mode>,
    pub current: Mode,
    pub scale: f64,
}

impl Display {
    pub fn read() -> Result<Self> {
        let output = niri("Outputs", "Outputs")?[OUTPUT].take();
        let modes: Vec<Mode> = serde_json::from_value(output["modes"].clone())?;
        let idx = output["current_mode"].as_u64().context("No current mode")? as usize;
        let current = *modes.get(idx).context("Missing mode")?;
        let scale = output["logical"]["scale"].as_f64().context("No scale")?;
        Ok(Self {
            modes,
            current,
            scale,
        })
    }
}

#[derive(Deserialize, Serialize, Clone, Copy)]
pub enum Change {
    Mode(Mode),
    Scale(f64),
}

impl Change {
    fn previous(self, state: &Display) -> Result<Self> {
        match self {
            Self::Mode(mode) => {
                ensure!(state.modes.contains(&mode), "Mode unavailable");
                Ok(Self::Mode(state.current))
            }
            Self::Scale(value) => {
                ensure!((1.0..=2.5).contains(&value), "Scale out of range");
                Ok(Self::Scale(state.scale))
            }
        }
    }

    fn apply(self) -> Result<()> {
        let action = match self {
            Self::Mode(m) => {
                json!({"Mode":{"mode":{"Specific":{"width":m.width,"height":m.height,"refresh":m.refresh_rate as f64 / 1000.}}}})
            }
            Self::Scale(scale) => json!({"Scale":{"scale":{"Specific":scale}}}),
        };
        let reply = niri_stream(&json!({"Output":{"output":OUTPUT,"action":action}}))?.1;
        ensure!(
            reply["OutputConfigChanged"] == "Applied",
            "Output unavailable"
        );
        Ok(())
    }
}

pub struct Preview {
    child: Child,
    pub deadline: Instant,
}

impl Preview {
    pub fn start(change: Change) -> Result<Self> {
        let mut child = Command::new(env::current_exe()?)
            .arg("--display-guard")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        writeln!(
            child.stdin.as_mut().unwrap(),
            "{}",
            serde_json::to_string(&change)?
        )?;
        let mut ack = [0u8];
        if child.stdout.take().unwrap().read_exact(&mut ack).is_err() {
            child.wait()?;
            anyhow::bail!("Could not preview display change");
        }
        Ok(Self {
            child,
            deadline: Instant::now() + TIMEOUT,
        })
    }

    pub fn finish(mut self, keep: bool) -> Result<()> {
        let mut input = self.child.stdin.take().unwrap();
        if keep {
            input.write_all(b"K")?;
        }
        drop(input);
        ensure!(self.child.wait()?.success(), "Display restoration failed");
        Ok(())
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = self.child.wait();
    }
}

pub fn guard() -> Result<()> {
    let lock = PathBuf::from(env::var_os("XDG_RUNTIME_DIR").context("No session")?)
        .join("panel-display.lock");
    let _lock = File::options().create(true).append(true).open(lock)?;
    _lock.try_lock()?;
    let line = io::stdin()
        .lock()
        .lines()
        .next()
        .context("Missing change")??;
    let change: Change = serde_json::from_str(&line)?;
    let previous = change.previous(&Display::read()?)?;
    if let Err(error) = change.apply() {
        // A dropped IPC reply need not mean the compositor ignored the change.
        let _ = previous.apply();
        return Err(error);
    }
    let mut fd = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut input = [0u8];
    let confirmed = io::stdout()
        .write_all(b"Y")
        .and_then(|_| io::stdout().flush())
        .is_ok()
        && unsafe { libc::poll(&mut fd, 1, TIMEOUT.as_millis() as i32) } > 0
        && io::stdin().read_exact(&mut input).is_ok()
        && input == *b"K";
    if !confirmed {
        previous.apply()?;
    }
    Ok(())
}
