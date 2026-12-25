//! App settings in one small JSON file.
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
#[derive(Serialize, Deserialize)]
struct Settings {
    version: u32,
    agent_log: bool,
}
const VERSION: u32 = 1;
const NAME: &str = "settings.json";
/// Whether agent logging is on. Anything unreadable means off.
pub(crate) fn load(base: &Path) -> bool {
    fs::read(base.join(NAME))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Settings>(&bytes).ok())
        .is_some_and(|s| s.version == VERSION && s.agent_log)
}
pub(crate) fn save(base: &Path, agent_log: bool) -> io::Result<()> {
    let bytes = serde_json::to_vec(&Settings {
        version: VERSION,
        agent_log,
    })?;
    fs::create_dir_all(base)?;
    // Replaced in one step so that a crash cannot leave half a file.
    let temporary = base.join("settings.json.tmp");
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, base.join(NAME)).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn temp() -> std::path::PathBuf {
        let id = crate::ids::fresh().unwrap().0;
        std::env::temp_dir().join(format!("baton-settings-{id:032x}"))
    }
    #[test]
    fn saved_value_is_loaded_and_no_temporary_file_remains() {
        let base = temp();
        assert!(!load(&base));
        for value in [true, false, true] {
            save(&base, value).unwrap();
            assert_eq!(load(&base), value);
        }
        let names: Vec<_> = fs::read_dir(&base)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["settings.json"]);
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn anything_unreadable_means_off() {
        let base = temp();
        fs::create_dir(&base).unwrap();
        for text in ["", "{", "{\"version\":2,\"agent_log\":true}", "[]"] {
            fs::write(base.join("settings.json"), text).unwrap();
            assert!(!load(&base), "{text}");
        }
        fs::remove_dir_all(base).unwrap();
    }
}
