//! Battery readout for the panel's "Power" widget: this Mac plus every connected
//! Bluetooth peripheral (AirPods / mouse / keyboard / trackpad / …). The Mac comes
//! from `pmset`; peripherals from `system_profiler SPBluetoothDataType -json`, whose
//! battery key NAMES vary by macOS version and device — so we scan each device for
//! any `*batter*` field rather than hardcoding one, and collapse AirPods' left/right
//! to a single representative percent.

use std::process::Command;

use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Battery {
    pub id: String,
    pub name: String,
    /// Icon hint: "mac" | "mouse" | "keyboard" | "trackpad" | "airpods" | "watch" | "bluetooth".
    pub kind: String,
    pub percent: u32,
    pub charging: bool,
}

/// The Mac first, then any Bluetooth peripheral that reports a battery level.
pub fn read_batteries() -> Vec<Battery> {
    let mut out = Vec::new();
    if let Some((percent, charging)) = read_mac() {
        out.push(Battery {
            id: "mac".into(),
            name: "This Mac".into(),
            kind: "mac".into(),
            percent,
            charging,
        });
    }
    out.extend(read_bluetooth());
    out
}

/// Mac battery via `pmset -g batt` → (percent, is_plugged_in). None if no battery
/// (e.g. a desktop) or pmset is unavailable. Shared with the status watcher.
pub fn read_mac() -> Option<(u32, bool)> {
    let out = Command::new("pmset").args(["-g", "batt"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let pct = parse_pct(&text)?;
    // The header line reads "Now drawing from 'AC Power'" when plugged in.
    Some((pct, text.contains("AC Power")))
}

/// The battery percentage is the run of digits immediately preceding the first '%'.
pub fn parse_pct(text: &str) -> Option<u32> {
    let idx = text.find('%')?;
    let digits: String = text[..idx].chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.chars().rev().collect::<String>().parse().ok()
}

fn read_bluetooth() -> Vec<Battery> {
    let out = match Command::new("system_profiler").args(["SPBluetoothDataType", "-json"]).output() {
        Ok(o) if o.status.success() => o.stdout,
        _ => return Vec::new(),
    };
    match serde_json::from_slice::<Value>(&out) {
        Ok(json) => parse_bluetooth_json(&json),
        Err(_) => Vec::new(),
    }
}

/// Parse the `SPBluetoothDataType -json` tree into a battery per connected device.
/// Pure (takes the parsed JSON) so it's unit-tested against fixtures.
fn parse_bluetooth_json(json: &Value) -> Vec<Battery> {
    let mut out = Vec::new();
    let Some(controllers) = json.get("SPBluetoothDataType").and_then(|v| v.as_array()) else {
        return out;
    };
    for ctrl in controllers {
        let Some(connected) = ctrl.get("device_connected").and_then(|v| v.as_array()) else {
            continue;
        };
        for entry in connected {
            let Some(obj) = entry.as_object() else { continue };
            for (name, props) in obj {
                if let Some(b) = device_from(name, props) {
                    out.push(b);
                }
            }
        }
    }
    out
}

fn device_from(name: &str, props: &Value) -> Option<Battery> {
    let props = props.as_object()?;
    let mut main: Option<u32> = None;
    let mut parts: Vec<u32> = Vec::new();
    let mut charging = false;
    for (k, v) in props {
        let kl = k.to_lowercase();
        if kl.contains("batter") {
            if let Some(p) = value_percent(v) {
                if kl.contains("main") || kl.contains("single") || kl.contains("combined") {
                    main = Some(p);
                } else if kl.contains("case") {
                    // The AirPods case isn't the device's own charge — ignore it.
                } else {
                    parts.push(p);
                }
            }
        } else if kl.contains("charg") {
            // e.g. device_batteryLevelStatus / device_isCharging: "true".
            if v.as_str() == Some("true") || v.as_bool() == Some(true) {
                charging = true;
            }
        }
    }
    // Prefer an explicit main/single reading; else the lowest of left/right buds.
    let percent = main.or_else(|| parts.iter().copied().min())?;
    let minor = props.get("device_minorType").and_then(|v| v.as_str()).unwrap_or("");
    Some(Battery {
        id: format!("bt:{name}"),
        name: name.to_string(),
        kind: classify_kind(name, minor),
        percent,
        charging,
    })
}

/// A battery value may be a string ("80%") or a bare number (80).
fn value_percent(v: &Value) -> Option<u32> {
    if let Some(s) = v.as_str() {
        let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
        return digits.parse::<u32>().ok().filter(|p| *p <= 100);
    }
    v.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|p| *p <= 100)
}

fn classify_kind(name: &str, minor: &str) -> String {
    let n = format!("{name} {minor}").to_lowercase();
    if n.contains("airpod") || n.contains("headphone") || n.contains("earbud") || n.contains("buds") {
        "airpods"
    } else if n.contains("mouse") {
        "mouse"
    } else if n.contains("keyboard") {
        "keyboard"
    } else if n.contains("trackpad") {
        "trackpad"
    } else if n.contains("watch") {
        "watch"
    } else {
        "bluetooth"
    }
    .to_string()
}

/// Read all batteries off the UI thread (`system_profiler` takes ~1s).
#[tauri::command]
pub async fn get_batteries() -> Vec<Battery> {
    tauri::async_runtime::spawn_blocking(read_batteries).await.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mac_percent() {
        assert_eq!(parse_pct(" -InternalBattery-0\t87%; discharging;"), Some(87));
        assert_eq!(parse_pct("100%; charged"), Some(100));
        assert_eq!(parse_pct("no battery here"), None);
    }

    #[test]
    fn value_percent_handles_string_and_number() {
        assert_eq!(value_percent(&Value::from("80%")), Some(80));
        assert_eq!(value_percent(&Value::from(55u64)), Some(55));
        assert_eq!(value_percent(&Value::from("nope")), None);
        assert_eq!(value_percent(&Value::from(150u64)), None); // out of range
    }

    #[test]
    fn classify_kind_maps_devices() {
        assert_eq!(classify_kind("AirPods Pro", "Headphones"), "airpods");
        assert_eq!(classify_kind("Magic Mouse", "Mouse"), "mouse");
        assert_eq!(classify_kind("Magic Keyboard", ""), "keyboard");
        assert_eq!(classify_kind("Someone's Speaker", ""), "bluetooth");
    }

    #[test]
    fn parses_multi_device_fixture() {
        let json: Value = serde_json::from_str(
            r#"{"SPBluetoothDataType":[{"device_connected":[
                {"AirPods Pro":{"device_minorType":"Headphones","device_batteryLevelLeft":"70%","device_batteryLevelRight":"90%","device_batteryLevelCase":"100%"}},
                {"Magic Mouse":{"device_minorType":"Mouse","device_batteryLevelMain":"55%"}},
                {"No Battery Speaker":{"device_minorType":"Audio"}}
            ]}]}"#,
        )
        .unwrap();
        let bats = parse_bluetooth_json(&json);
        assert_eq!(bats.len(), 2); // the speaker (no battery) is dropped
        let airpods = bats.iter().find(|b| b.kind == "airpods").unwrap();
        assert_eq!(airpods.percent, 70); // min(left, right); case ignored
        let mouse = bats.iter().find(|b| b.kind == "mouse").unwrap();
        assert_eq!(mouse.percent, 55);
    }

    #[test]
    fn empty_or_no_controllers_yields_nothing() {
        assert!(parse_bluetooth_json(&serde_json::json!({})).is_empty());
        assert!(parse_bluetooth_json(&serde_json::json!({"SPBluetoothDataType":[{}]})).is_empty());
    }
}
