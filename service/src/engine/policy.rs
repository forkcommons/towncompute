//! When this computer stops helping others: pause, battery and heat. Its own
//! questions still run on battery or when hot. A pause by staff stops them too,
//! as with LUCID.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::state::{lock, Saved};
use super::Engine;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Readings {
    pub on_battery: bool,
    pub hottest_c: Option<f32>,
    /// Stays set until the computer is 5 degrees below the limit.
    pub too_hot: bool,
}

#[derive(Default)]
pub struct Policy(Mutex<Readings>);

impl Policy {
    /// Why this computer does not help now, in plain words.
    pub fn paused(&self, saved: &Saved) -> Option<&'static str> {
        reason(saved, *lock(&self.0))
    }
}

pub fn reason(saved: &Saved, now: Readings) -> Option<&'static str> {
    if saved.manual_pause {
        Some("Paused by staff.")
    } else if saved.auto_pause_on_battery && now.on_battery {
        Some("Paused: this computer runs on its battery.")
    } else if saved.thermal_limit_c.is_some() && now.too_hot {
        Some("Paused: this computer is too hot.")
    } else {
        None
    }
}

pub fn next(before: Readings, limit: Option<f32>, on_battery: bool, hot: Option<f32>) -> Readings {
    let too_hot = match (limit, hot) {
        (Some(limit), Some(now)) => now >= limit || (before.too_hot && now > limit - 5.0),
        _ => false,
    };
    Readings {
        on_battery,
        hottest_c: hot,
        too_hot,
    }
}

pub async fn watch(engine: Arc<Engine>) {
    // A Mac on mains power must not sleep while it helps. `-w` ends this
    // program together with the engine.
    #[cfg(target_os = "macos")]
    let _awake = tokio::process::Command::new("/usr/bin/caffeinate")
        .args(["-s", "-w", &std::process::id().to_string()])
        .spawn();
    let mut sensors = sysinfo::Components::new_with_refreshed_list();
    loop {
        sensors.refresh();
        // Windows gives no useful sensor to a normal program, as with LUCID.
        let hot = sensors
            .iter()
            .map(|sensor| sensor.temperature())
            .filter(|t| !cfg!(windows) && t.is_finite() && *t > 0.0)
            .reduce(f32::max);
        let battery = on_battery().await;
        let limit = engine.saved.get().thermal_limit_c;
        engine.runner.unload_idle();
        {
            let mut readings = lock(&engine.policy.0);
            *readings = next(*readings, limit, battery, hot);
        }
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}

#[cfg(target_os = "linux")]
async fn on_battery() -> bool {
    std::fs::read_dir("/sys/class/power_supply")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            // A mouse or a keyboard also reports a battery; skip those.
            let read = |name: &str| std::fs::read_to_string(entry.path().join(name));
            read("type").is_ok_and(|kind| kind.trim() == "Battery")
                && !read("scope").is_ok_and(|scope| scope.trim() == "Device")
        })
        .any(|entry| {
            std::fs::read_to_string(entry.path().join("status"))
                .is_ok_and(|status| status.trim() == "Discharging")
        })
}

#[cfg(target_os = "macos")]
async fn on_battery() -> bool {
    tokio::process::Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .output()
        .await
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("'Battery Power'"))
}

#[cfg(windows)]
async fn on_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: the call only writes into this structure.
    let known = unsafe { GetSystemPowerStatus(&mut status) } != 0;
    known && windows_on_battery(status.ACLineStatus, status.BatteryFlag)
}

/// `line` 0 means "not on mains power". `battery` 128 means "no battery", and
/// 255 means "not known": some desktop computers report that.
#[cfg(any(windows, test))]
pub fn windows_on_battery(line: u8, battery: u8) -> bool {
    line == 0 && battery & 128 == 0
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
async fn on_battery() -> bool {
    false
}
