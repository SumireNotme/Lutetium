//! Shared local protocol and user settings.
pub mod fault;
pub mod ipc;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
pub const VERSION: u32 = 3;
pub mod apps;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Shortcut {
    pub modifiers: u32,
    pub key: u32,
}
impl Shortcut {
    pub fn valid(self) -> bool {
        self.modifiers & !15 == 0
            && self.modifiers & 11 != 0
            && matches!(self.key,48..=57|65..=90|112..=122)
            && self
                != (Self {
                    modifiers: 9,
                    key: 121,
                })
    }
    pub fn label(self) -> String {
        let mut parts = Vec::new();
        for (mask, label) in [(8, "Win"), (2, "Ctrl"), (1, "Alt"), (4, "Shift")] {
            if self.modifiers & mask != 0 {
                parts.push(label.to_owned())
            }
        }
        parts.push(if self.key >= 112 {
            format!("F{}", self.key - 111)
        } else {
            (self.key as u8 as char).to_string()
        });
        parts.join(" + ")
    }
}
pub fn defaults() -> [Shortcut; 2] {
    [
        Shortcut {
            modifiers: 12,
            key: 81,
        },
        Shortcut {
            modifiers: 14,
            key: 81,
        },
    ]
}
fn enabled() -> bool {
    true
}
fn resume() -> u32 {
    200
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Always,
    #[serde(alias = "on_monitor_entry")]
    RestoreOnEntry,
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Monitor {
    pub key: String,
    pub name: String,
    pub primary: bool,
    pub mirrored: bool,
}

pub fn home() -> PathBuf {
    std::env::current_exe()
        .expect("Executable location")
        .parent()
        .unwrap()
        .to_owned()
}
pub fn data() -> PathBuf {
    home().join("data")
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub schema: u32,
    pub enabled: bool,
    pub delay_ms: u32,
    pub pause_ctrl: bool,
    pub start_with_windows: bool,
    pub theme: String,
    pub full_trace: bool,
    #[serde(default = "enabled")]
    pub manual: bool,
    #[serde(default = "resume")]
    pub resume_ms: u32,
    #[serde(default = "defaults")]
    pub shortcuts: [Shortcut; 2],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<apps::Application>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub monitors: BTreeMap<String, Mode>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: 1,
            enabled: false,
            delay_ms: 100,
            pause_ctrl: true,
            start_with_windows: false,
            theme: "system".into(),
            full_trace: true,
            manual: true,
            resume_ms: resume(),
            shortcuts: defaults(),
            excluded: Vec::new(),
            monitors: BTreeMap::new(),
        }
    }
}
impl Settings {
    pub fn valid(&self) -> bool {
        self.schema == 1
            && self.monitors.len() <= 256
            && self.monitors.keys().all(|k| {
                k.len() == 16
                    && k.bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            })
            && self.delay_ms <= 1000
            && (100..=500).contains(&self.resume_ms)
            && self.resume_ms.is_multiple_of(50)
            && self.shortcuts.into_iter().all(Shortcut::valid)
            && self.shortcuts[0] != self.shortcuts[1]
            && self.excluded.len() <= 256
            && self
                .excluded
                .iter()
                .enumerate()
                .all(|(i, a)| a.valid() && !self.excluded[..i].iter().any(|b| a.matches(b)))
            && self
                .excluded
                .iter()
                .map(|a| a.path.len() + a.app_id.len())
                .sum::<usize>()
                <= 65536
            && matches!(self.theme.as_str(), "system" | "light" | "dark")
    }
}
// Both directions of IPC v3 must remain readable by 0.1.4. Only rewrite
// monitor values in the wire snapshot, never user strings or the TOML.
fn wire_settings<S: serde::Serializer>(
    settings: &Settings,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if !settings
        .monitors
        .values()
        .any(|mode| *mode == Mode::RestoreOnEntry)
    {
        return settings.serialize(serializer);
    }
    let mut snapshot = serde_json::to_value(settings).map_err(serde::ser::Error::custom)?;
    if let Some(modes) = snapshot.get_mut("monitors").and_then(|v| v.as_object_mut()) {
        for (key, mode) in &settings.monitors {
            if *mode == Mode::RestoreOnEntry {
                modes.insert(key.clone(), "on_monitor_entry".into());
            }
        }
    }
    snapshot.serialize(serializer)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Command {
    State,
    Apply {
        revision: u64,
        #[serde(serialize_with = "wire_settings")]
        settings: Settings,
    },
    Report,
    Exit,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct View {
    pub version: u32,
    pub revision: u64,
    #[serde(serialize_with = "wire_settings")]
    pub settings: Settings,
    pub monitors: Vec<Monitor>,
    pub status: String,
    pub error: String,
    pub marker: bool,
    pub diagnostics: String,
    pub stopping: bool,
    pub locked: bool,
    pub available: [bool; 2],
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration_and_conflicts() {
        let mut s:Settings=toml::from_str("schema=1\nenabled=true\ndelay_ms=174\npause_ctrl=false\nstart_with_windows=false\ntheme='dark'\nfull_trace=false").unwrap();
        assert!(s.valid() && s.manual && s.enabled && !s.pause_ctrl);
        assert_eq!(s.resume_ms, 200);
        assert_eq!(s.shortcuts, defaults());
        s.resume_ms = 125;
        assert!(!s.valid());
        s.resume_ms = 500;
        s.shortcuts.swap(0, 1);
        assert!(s.valid());
        s.shortcuts[0] = s.shortcuts[1];
        assert!(!s.valid());
    }
    #[test]
    fn safe_defaults() {
        let mut s = Settings::default();
        assert!(!s.enabled && s.full_trace && s.pause_ctrl);
        assert_eq!(s.delay_ms, 100);
        assert!(s.valid());
        s.delay_ms = 1001;
        assert!(!s.valid());
    }
    #[test]
    fn entry_mode_keeps_the_v3_wire_spelling_only() {
        let mut settings = Settings::default();
        settings
            .monitors
            .insert("0011223344556677".into(), Mode::RestoreOnEntry);
        settings.excluded.push(apps::Application {
            path: r"C:\Test\restore_on_entry.exe".into(),
            app_id: "restore_on_entry".into(),
        });
        let cmd = Command::Apply {
            revision: 1,
            settings: settings.clone(),
        };
        let json = serde_json::to_value(&cmd).unwrap();
        assert_eq!(
            json["Apply"]["settings"]["monitors"]["0011223344556677"],
            "on_monitor_entry"
        );
        let Command::Apply {
            settings: received, ..
        } = serde_json::from_value(json).unwrap()
        else {
            panic!()
        };
        assert_eq!(received, settings);
        assert!(
            toml::to_string(&settings)
                .unwrap()
                .contains("0011223344556677 = \"restore_on_entry\"")
        );
    }
    #[test]
    fn protocol_round_trip() {
        let s = Settings::default();
        let r: Settings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(r, s);
        assert!(serde_json::from_str::<Command>("\"Run\"").is_err());
    }
}
