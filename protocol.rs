use serde::{Deserialize, Serialize};

// The broker accepts typed actions only. Neither arbitrary WPA requests nor
// command lines can cross the privilege boundary.
#[derive(Serialize, Deserialize)]
pub enum Request {
    Status,
    Scan,
    Join {
        ssid: Vec<u8>,
        password: Option<String>,
    },
    Connect(u32),
    Forget {
        id: u32,
        profile: String,
    },
    Disconnect,
    Performance,
    Balanced,
    Powersave,
    Suspend,
    Reboot,
    PowerOff,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Wireless {
    pub connected: Option<u32>,
    pub known: Vec<(u32, String)>,
    pub removable: Vec<(u32, String)>,
    pub nearby: Vec<(Vec<u8>, bool)>,
}
