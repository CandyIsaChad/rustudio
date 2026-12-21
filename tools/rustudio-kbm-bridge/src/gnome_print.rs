use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

const SCHEMA: &str = "org.gnome.shell.keybindings";
const KEY: &str = "show-screenshot-ui";

enum Cmd {
    Suppress,
    Restore,
    Shutdown,
}

/// Temporarily disables GNOME's global `Print` screenshot shortcut (`show-screenshot-ui`)
/// while `rustudio-kbm-bridge` is actively captured so bare `PrintScreen` triggers
/// an iPad screenshot instead of launching the Linux screenshot UI.
///
/// Runs all `gsettings` calls on a single FIFO worker thread (zero UI-thread lag),
/// persists a backup file for crash recovery, and restores the original value on
/// unfocus, `Alt+Tab`, window close, and drop. `<Shift>Print` and `<Alt>Print`
/// remain untouched so Linux screenshots stay available at any time.
pub struct GnomePrintGuard {
    tx: Option<mpsc::Sender<Cmd>>,
    handle: Option<JoinHandle<()>>,
}

impl GnomePrintGuard {
    pub fn new() -> Self {
        if !is_gnome_desktop() {
            return Self {
                tx: None,
                handle: None,
            };
        }
        let (tx, rx) = mpsc::channel::<Cmd>();
        let handle = thread::Builder::new()
            .name("rustudio-kbm-gsettings".into())
            .spawn(move || worker_loop(rx))
            .ok();
        Self {
            tx: Some(tx),
            handle,
        }
    }

    pub fn set_suppressed(&self, suppressed: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(if suppressed {
                Cmd::Suppress
            } else {
                Cmd::Restore
            });
        }
    }
}

impl Drop for GnomePrintGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Cmd::Shutdown);
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn is_gnome_desktop() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .map(|v| v.to_ascii_lowercase().contains("gnome"))
        .unwrap_or(false)
}

fn backup_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join(".cache")
            .join("rustudio-kbm-bridge")
            .join("show-screenshot-ui.bak"),
    )
}

fn gsettings_get() -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", SCHEMA, KEY])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!val.is_empty()).then_some(val)
}

fn gsettings_set(val: &str) -> bool {
    Command::new("gsettings")
        .args(["set", SCHEMA, KEY, val])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn is_empty_binding(val: &str) -> bool {
    let trimmed = val.trim();
    trimmed == "[]" || trimmed == "@as []"
}

fn worker_loop(rx: mpsc::Receiver<Cmd>) {
    let bak = backup_path();
    let mut saved: Option<String> = None;

    // Recover if a previous run died hard while holding the shortcut suppressed.
    if let Some(path) = &bak {
        if let Ok(prev) = std::fs::read_to_string(path) {
            let prev = prev.trim();
            if !prev.is_empty() && !is_empty_binding(prev) && gsettings_set(prev) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    let restore = |saved: &mut Option<String>| {
        if let Some(orig) = saved.take() {
            if gsettings_set(&orig) {
                if let Some(path) = &bak {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    };

    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Suppress => {
                if saved.is_some() {
                    continue;
                }
                if let Some(current) = gsettings_get() {
                    if !is_empty_binding(&current) {
                        if let Some(path) = &bak {
                            if let Some(dir) = path.parent() {
                                let _ = std::fs::create_dir_all(dir);
                            }
                            let _ = std::fs::write(path, &current);
                        }
                        if gsettings_set("[]") {
                            saved = Some(current);
                        } else if let Some(path) = &bak {
                            let _ = std::fs::remove_file(path);
                        }
                    }
                }
            }
            Cmd::Restore => restore(&mut saved),
            Cmd::Shutdown => {
                restore(&mut saved);
                break;
            }
        }
    }
    restore(&mut saved);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_binding_detection() {
        assert!(is_empty_binding("[]"));
        assert!(is_empty_binding("@as []"));
        assert!(is_empty_binding("  []  "));
        assert!(!is_empty_binding("['Print']"));
    }
}
