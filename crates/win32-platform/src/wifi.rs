//! Native Windows Wi-Fi Scanner & Connector (Zero Admin, Zero `Shell_TrayWnd` Wakeup!)
//!
//! Uses `netsh wlan` with `CREATE_NO_WINDOW` on a dedicated background worker thread so
//! opening the macOS Wi-Fi Popover NEVER blocks the UI thread and NEVER wakes up Windows'
//! native Taskbar (`Shell_TrayWnd`).

use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal_pct: u8,
    pub secured: bool,
    pub connected: bool,
    pub security_label: String,
}

#[derive(Debug, Clone, Default)]
pub struct WifiSnapshot {
    pub adapter_present: bool,
    pub connected_ssid: Option<String>,
    pub connected_signal: u8,
    pub connected_security: String,
    pub networks: Vec<WifiNetwork>,
}

#[derive(Debug, Clone)]
pub enum WifiCommand {
    Scan,
    Connect(String),
    Disconnect,
}

/// Spawns the background Wi-Fi worker thread.
pub fn spawn_wifi_worker() -> (Sender<WifiCommand>, Receiver<WifiSnapshot>) {
    let (req_tx, req_rx) = mpsc::channel::<WifiCommand>();
    let (res_tx, res_rx) = mpsc::channel::<WifiSnapshot>();

    std::thread::Builder::new()
        .name("wifi-worker".into())
        .spawn(move || {
            while let Ok(cmd) = req_rx.recv() {
                match cmd {
                    WifiCommand::Scan => {
                        let snap = query_wifi_snapshot();
                        let _ = res_tx.send(snap);
                    }
                    WifiCommand::Connect(ssid) => {
                        let _ = run_netsh(&["wlan", "connect", &format!("name={ssid}")]);
                        std::thread::sleep(std::time::Duration::from_millis(650));
                        let snap = query_wifi_snapshot();
                        let _ = res_tx.send(snap);
                    }
                    WifiCommand::Disconnect => {
                        let _ = run_netsh(&["wlan", "disconnect"]);
                        std::thread::sleep(std::time::Duration::from_millis(350));
                        let snap = query_wifi_snapshot();
                        let _ = res_tx.send(snap);
                    }
                }
            }
        })
        .ok();

    (req_tx, res_rx)
}

fn run_netsh(args: &[&str]) -> Option<String> {
    let out = Command::new("netsh")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Queries current Wi-Fi connection and nearby networks synchronously (call on background thread).
pub fn query_wifi_snapshot() -> WifiSnapshot {
    let iface_out = run_netsh(&["wlan", "show", "interfaces"]).unwrap_or_default();
    let nets_out = run_netsh(&["wlan", "show", "networks", "mode=bssid"]).unwrap_or_default();
    parse_wifi_snapshot(&iface_out, &nets_out)
}

/// Pure parser for `netsh wlan show interfaces` + `netsh wlan show networks mode=bssid`.
pub fn parse_wifi_snapshot(iface_out: &str, nets_out: &str) -> WifiSnapshot {
    let mut snap = WifiSnapshot::default();

    let mut cur_state_connected = false;
    let mut cur_ssid: Option<String> = None;
    let mut cur_signal: u8 = 0;
    let mut cur_auth = String::new();

    for line in iface_out.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_lowercase();
            let val = v.trim();
            if key == "name" && !val.is_empty() {
                snap.adapter_present = true;
            } else if key == "state" {
                cur_state_connected = val.eq_ignore_ascii_case("connected");
            } else if key == "ssid" && !val.is_empty() {
                cur_ssid = Some(val.to_string());
            } else if key == "signal" {
                cur_signal = val
                    .trim_end_matches('%')
                    .trim()
                    .parse::<u8>()
                    .unwrap_or(0)
                    .min(100);
            } else if key == "authentication" && !val.is_empty() {
                cur_auth = val.to_string();
            }
        }
    }

    if cur_state_connected {
        snap.connected_ssid = cur_ssid.clone();
        snap.connected_signal = cur_signal;
        snap.connected_security = if cur_auth.is_empty() {
            "Secured".into()
        } else {
            cur_auth
        };
    }

    // Parse nearby networks (deduplicating by SSID and keeping strongest BSSID signal)
    let mut by_ssid: HashMap<String, WifiNetwork> = HashMap::new();
    let mut active_ssid: Option<String> = None;
    let mut active_auth = String::new();

    for line in nets_out.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            let key_low = key.to_lowercase();
            let val = v.trim();

            if key_low.starts_with("ssid ") {
                if !val.is_empty() {
                    snap.adapter_present = true;
                    active_ssid = Some(val.to_string());
                    active_auth.clear();
                    let is_conn = snap.connected_ssid.as_deref() == Some(val);
                    by_ssid.entry(val.to_string()).or_insert_with(|| WifiNetwork {
                        ssid: val.to_string(),
                        signal_pct: if is_conn { snap.connected_signal } else { 0 },
                        secured: true,
                        connected: is_conn,
                        security_label: "Secured".into(),
                    });
                } else {
                    active_ssid = None;
                }
            } else if key_low == "authentication" {
                if let Some(ref ssid) = active_ssid {
                    active_auth = val.to_string();
                    let secured = !val.eq_ignore_ascii_case("open");
                    if let Some(entry) = by_ssid.get_mut(ssid) {
                        entry.secured = secured;
                        entry.security_label = if secured {
                            val.to_string()
                        } else {
                            "Open".into()
                        };
                    }
                }
            } else if key_low == "signal" {
                if let Some(ref ssid) = active_ssid {
                    let sig = val
                        .trim_end_matches('%')
                        .trim()
                        .parse::<u8>()
                        .unwrap_or(0)
                        .min(100);
                    if let Some(entry) = by_ssid.get_mut(ssid) {
                        if sig > entry.signal_pct {
                            entry.signal_pct = sig;
                        }
                        if !active_auth.is_empty() {
                            entry.security_label = active_auth.clone();
                        }
                    }
                }
            }
        }
    }

    let mut list: Vec<WifiNetwork> = by_ssid
        .into_values()
        .filter(|n| !n.connected)
        .collect();
    list.sort_by(|a, b| {
        b.signal_pct
            .cmp(&a.signal_pct)
            .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
    snap.networks = list;
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_netsh_wlan_interfaces_and_networks_cleanly() {
        let iface = "\
There is 1 interface on the system:

    Name                   : Wi-Fi
    State                  : connected
    SSID                   : Nguyen Hoang 5G
    Authentication         : WPA2-Personal
    Signal                 : 92%
";
        let nets = "\
SSID 1 : Nguyen Hoang 5G
    Authentication          : WPA2-Personal
    BSSID 1                 : aa:bb:cc:dd:ee:01
         Signal             : 92%

SSID 2 : CoffeeShop_Free
    Authentication          : Open
    BSSID 1                 : aa:bb:cc:dd:ee:02
         Signal             : 64%

SSID 3 : Office_5G
    Authentication          : WPA3-Personal
    BSSID 1                 : aa:bb:cc:dd:ee:03
         Signal             : 78%
    BSSID 2                 : aa:bb:cc:dd:ee:04
         Signal             : 85%
";
        let snap = parse_wifi_snapshot(iface, nets);
        assert!(snap.adapter_present);
        assert_eq!(snap.connected_ssid.as_deref(), Some("Nguyen Hoang 5G"));
        assert_eq!(snap.connected_signal, 92);
        assert_eq!(snap.networks.len(), 2);
        assert_eq!(snap.networks[0].ssid, "Office_5G");
        assert_eq!(snap.networks[0].signal_pct, 85);
        assert!(snap.networks[0].secured);
        assert_eq!(snap.networks[1].ssid, "CoffeeShop_Free");
        assert!(!snap.networks[1].secured);
    }
}
