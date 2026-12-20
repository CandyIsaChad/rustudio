//! Import settings and custom tool tabs from an existing Roblox Studio
//! installation (Windows `%LOCALAPPDATA%\Roblox`, macOS `~/Library/Roblox` &
//! `com.roblox.RobloxStudio.plist`, Linux Vinegar prefixes, or a user-picked
//! folder / XML / JSON file).
//!
//! Only editor preferences and ribbon tab definitions are read — Roblox cookies,
//! credentials, and session files are never opened or inspected.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::studio_settings::{self, Kind, Val, DEFS};

/// One control inside an imported Studio custom ribbon tab (`CustomRibbonTabs/*.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomRibbonControl {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub action_plugin: Option<String>,
    #[serde(default)]
    pub action_item: Option<String>,
    #[serde(default)]
    pub setting_item: Option<String>,
    #[serde(default)]
    pub label: String,
}

/// An imported Studio custom tool tab rendered alongside Rustudio's built-in ribbon tabs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomRibbonTab {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub controls: Vec<CustomRibbonControl>,
}

/// How an imported Studio ribbon control maps onto Rustudio's ribbon actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappedControl {
    Separator,
    Action {
        icon: &'static str,
        label: &'static str,
        action: &'static str,
    },
    Unmapped,
}

/// Maps a Roblox Studio ribbon control to a Rustudio action (or separator).
pub fn map_studio_control(ctrl: &CustomRibbonControl) -> MappedControl {
    if ctrl.kind.eq_ignore_ascii_case("Separator")
        || ctrl.id.to_ascii_lowercase().contains("separator")
    {
        return MappedControl::Separator;
    }
    let hay = format!(
        "{} {} {} {}",
        ctrl.id,
        ctrl.action_item.as_deref().unwrap_or(""),
        ctrl.setting_item.as_deref().unwrap_or(""),
        ctrl.label,
    )
    .to_ascii_lowercase();

    let hit = |needle: &str| hay.contains(needle);
    if hit("select") && !hit("viewselector") && !hit("selection") {
        MappedControl::Action { icon: "pointer", label: "Select", action: "tool_select" }
    } else if hit("move") && !hit("remove") && !hit("draggermode") {
        MappedControl::Action { icon: "arrows-move", label: "Move", action: "tool_move" }
    } else if hit("scale") {
        MappedControl::Action { icon: "arrows-diagonal", label: "Scale", action: "tool_scale" }
    } else if hit("rotate") {
        MappedControl::Action { icon: "rotate", label: "Rotate", action: "tool_rotate" }
    } else if hit("transform") {
        MappedControl::Action { icon: "box-model-2", label: "Transform", action: "tool_move" }
    } else if hit("resetpivot") {
        MappedControl::Action { icon: "restore", label: "Reset Pivot", action: "pivot_reset" }
    } else if hit("pivot") {
        MappedControl::Action { icon: "focus-centered", label: "Pivot", action: "pivot" }
    } else if hit("terrain") {
        MappedControl::Action { icon: "mountain", label: "Terrain", action: "terrain_editor" }
    } else if hit("rigbuilder") || hit("avatarsettings") || hit("character") {
        MappedControl::Action { icon: "user-plus", label: "Character", action: "character" }
    } else if hit("animation") {
        MappedControl::Action { icon: "movie", label: "Animation", action: "bee_animate" }
    } else if hit("meshimporter") || hit("import3d") || hit("import_3d") {
        MappedControl::Action { icon: "file-import", label: "Import 3D", action: "import_3d" }
    } else if hit("script") && !hit("find") {
        MappedControl::Action { icon: "file-code", label: "Script", action: "script" }
    } else if hit("gui") || hit("frame") || hit("textlabel") || hit("textbutton") {
        MappedControl::Action { icon: "app-window", label: "GUI", action: "gui" }
    } else if hit("part") && !hit("particle") {
        MappedControl::Action { icon: "cube", label: "Part", action: "part" }
    } else if hit("ungroup") {
        MappedControl::Action { icon: "components-off", label: "Ungroup", action: "ungroup" }
    } else if hit("group") {
        MappedControl::Action { icon: "components", label: "Group", action: "group" }
    } else if hit("lock") {
        MappedControl::Action { icon: "lock", label: "Lock", action: "lock" }
    } else if hit("anchor") {
        MappedControl::Action { icon: "anchor", label: "Anchor", action: "anchor" }
    } else if hit("material") {
        MappedControl::Action { icon: "texture", label: "Material", action: "material_manager" }
    } else if hit("color") {
        MappedControl::Action { icon: "palette", label: "Color", action: "color" }
    } else if hit("union") {
        MappedControl::Action { icon: "layers-union", label: "Union", action: "union" }
    } else if hit("negate") {
        MappedControl::Action { icon: "layers-subtract", label: "Negate", action: "negate" }
    } else if hit("separate") {
        MappedControl::Action { icon: "layers-difference", label: "Separate", action: "separate" }
    } else if hit("intersect") {
        MappedControl::Action { icon: "layers-intersect", label: "Intersect", action: "intersect" }
    } else if hit("explorer") {
        MappedControl::Action { icon: "list-tree", label: "Explorer", action: "panel_explorer" }
    } else if hit("properties") {
        MappedControl::Action { icon: "list-details", label: "Properties", action: "panel_properties" }
    } else if hit("output") {
        MappedControl::Action { icon: "terminal-2", label: "Output", action: "panel_output" }
    } else if hit("commandbar") {
        MappedControl::Action { icon: "prompt", label: "Command Bar", action: "command_bar" }
    } else if hit("toolbox") {
        MappedControl::Action { icon: "tools", label: "Toolbox", action: "toolbox" }
    } else if hit("assetmanager") {
        MappedControl::Action { icon: "folders", label: "Assets", action: "asset_manager" }
    } else if hit("studiosettings") {
        MappedControl::Action { icon: "adjustments", label: "Studio Settings", action: "studio_settings" }
    } else if hit("gamesettings") || hit("experiencesettings") {
        MappedControl::Action { icon: "settings", label: "Settings", action: "experience_settings" }
    } else if hit("plugin") {
        MappedControl::Action { icon: "plug", label: "Plugins", action: "manage_plugins" }
    } else if hit("undo") {
        MappedControl::Action { icon: "arrow-back-up", label: "Undo", action: "undo" }
    } else if hit("redo") {
        MappedControl::Action { icon: "arrow-forward-up", label: "Redo", action: "redo" }
    } else if hit("duplicate") {
        MappedControl::Action { icon: "copy", label: "Duplicate", action: "duplicate" }
    } else if hit("delete") {
        MappedControl::Action { icon: "trash", label: "Delete", action: "delete" }
    } else if hit("play") || hit("test") {
        MappedControl::Action { icon: "player-play", label: "Play", action: "test" }
    } else if hit("stop") {
        MappedControl::Action { icon: "player-stop", label: "Stop", action: "stop" }
    } else if hit("run") {
        MappedControl::Action { icon: "player-track-next", label: "Run", action: "run" }
    } else {
        MappedControl::Unmapped
    }
}

/// A detected local Roblox Studio installation or user-chosen path.
#[derive(Debug, Clone)]
pub struct DetectedStudioSource {
    pub label: String,
    pub root_dir: PathBuf,
    pub settings_xmls: Vec<PathBuf>,
    pub custom_tabs_dirs: Vec<PathBuf>,
    pub ribbon_config_dirs: Vec<PathBuf>,
    pub wine_user_reg: Option<PathBuf>,
    pub macos_plist: Option<PathBuf>,
}

/// Parsed preview of what can be imported from a Studio source.
#[derive(Debug, Clone, Default)]
pub struct ImportPreview {
    /// `(class, prop, val)` entries matched against `studio_settings::DEFS`.
    pub studio_settings: Vec<(String, String, Val)>,
    /// `"Dark"` or `"Light"` when detected.
    pub theme: Option<String>,
    pub move_snap: Option<f32>,
    pub rotate_snap: Option<f32>,
    pub custom_tabs: Vec<CustomRibbonTab>,
    pub sources_read: Vec<String>,
    pub warnings: Vec<String>,
}

impl ImportPreview {
    pub fn is_empty(&self) -> bool {
        self.studio_settings.is_empty()
            && self.theme.is_none()
            && self.move_snap.is_none()
            && self.rotate_snap.is_none()
            && self.custom_tabs.is_empty()
    }
}

/// Summary returned after applying an import to the editor.
#[derive(Debug, Clone, Default)]
pub struct ImportSummary {
    pub settings_applied: usize,
    pub theme_applied: Option<String>,
    pub snap_applied: bool,
    pub tabs_imported: usize,
}

/// Modal state for `File > Import Studio Settings…`.
#[derive(Debug, Clone)]
pub struct ImportDialog {
    pub open: bool,
    pub detected: Vec<DetectedStudioSource>,
    pub selected: usize,
    pub custom_path: Option<PathBuf>,
    pub preview: ImportPreview,
    pub import_settings: bool,
    pub import_theme: bool,
    pub import_snap: bool,
    pub import_tabs: bool,
    pub status: Option<String>,
    scanned: bool,
}

impl Default for ImportDialog {
    fn default() -> Self {
        Self {
            open: false,
            detected: Vec::new(),
            selected: 0,
            custom_path: None,
            preview: ImportPreview::default(),
            import_settings: true,
            import_theme: true,
            import_snap: true,
            import_tabs: true,
            status: None,
            scanned: false,
        }
    }
}

impl ImportDialog {
    pub fn open_dialog(&mut self) {
        self.open = true;
        self.status = None;
        self.rescan();
    }

    pub fn rescan(&mut self) {
        self.scanned = true;
        self.detected = detect_studio_sources();
        if self.selected >= self.detected.len() {
            self.selected = 0;
        }
        self.rebuild_preview();
    }

    fn rebuild_preview(&mut self) {
        if let Some(path) = &self.custom_path {
            self.preview = scan_custom_path(path);
        } else if let Some(src) = self.detected.get(self.selected) {
            self.preview = scan_detected_source(src);
        } else {
            self.preview = ImportPreview::default();
        }
    }
}

// ------------------------------------------------------------------ detection

#[cfg(target_arch = "wasm32")]
pub fn detect_studio_sources() -> Vec<DetectedStudioSource> {
    Vec::new()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn detect_studio_sources() -> Vec<DetectedStudioSource> {
    let mut out = Vec::new();
    let mut seen_roots = HashSet::new();
    let mut push_root = |label: String, root: PathBuf, wine_reg: Option<PathBuf>, plist: Option<PathBuf>| {
        if !root.is_dir() {
            return;
        }
        let canon = root.canonicalize().unwrap_or_else(|_| root.clone());
        if !seen_roots.insert(canon) {
            return;
        }
        if let Some(src) = build_source_from_roblox_dir(label, root, wine_reg, plist) {
            out.push(src);
        }
    };

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let _ = &mut push_root;

    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            push_root("Roblox Studio (Windows)".into(), PathBuf::from(local).join("Roblox"), None, None);
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            let plist = home.join("Library/Preferences/com.roblox.RobloxStudio.plist");
            push_root(
                "Roblox Studio (macOS)".into(),
                home.join("Library/Roblox"),
                None,
                plist.is_file().then_some(plist),
            );
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(home) = dirs::home_dir() {
            let bases = [
                ("Vinegar (Flatpak)", home.join(".var/app/org.vinegarhq.Vinegar/data/vinegar")),
                ("Vinegar (Native)", home.join(".local/share/vinegar")),
            ];
            for (tag, base) in bases {
                // Vinegar shared appdata folder (where GlobalSettings_13.xml & CustomRibbonTabs live)
                let shared_roblox = base.join("appdata/Roblox");
                let mut reg_for_shared = None;
                let prefixes_dir = base.join("prefixes");
                if let Ok(entries) = std::fs::read_dir(&prefixes_dir) {
                    for entry in entries.flatten() {
                        let pfx = entry.path();
                        let reg = pfx.join("user.reg");
                        if reg.is_file() && reg_for_shared.is_none() {
                            reg_for_shared = Some(reg.clone());
                        }
                        let users_dir = pfx.join("drive_c/users");
                        if let Ok(users) = std::fs::read_dir(&users_dir) {
                            for u in users.flatten() {
                                let roblox = u.path().join("AppData/Local/Roblox");
                                let pfx_name = pfx.file_name().and_then(|n| n.to_str()).unwrap_or("prefix");
                                push_root(
                                    format!("Roblox Studio ({tag} / {pfx_name})"),
                                    roblox,
                                    reg.is_file().then_some(reg.clone()),
                                    None,
                                );
                            }
                        }
                    }
                }
                push_root(format!("Roblox Studio ({tag})"), shared_roblox, reg_for_shared, None);
            }
        }
    }

    out
}

#[cfg(not(target_arch = "wasm32"))]
fn build_source_from_roblox_dir(
    label: String,
    root_dir: PathBuf,
    wine_user_reg: Option<PathBuf>,
    macos_plist: Option<PathBuf>,
) -> Option<DetectedStudioSource> {
    let mut settings_xmls = Vec::new();
    for name in [
        "GlobalSettings_13.xml",
        "GlobalBasicSettings_13_Studio.xml",
        "GlobalBasicSettings_13.xml",
    ] {
        let p = root_dir.join(name);
        if p.is_file() {
            settings_xmls.push(p);
        }
    }

    let mut custom_tabs_dirs = Vec::new();
    let direct_custom = root_dir.join("CustomRibbonTabs");
    if direct_custom.is_dir() {
        custom_tabs_dirs.push(direct_custom);
    }
    if let Ok(entries) = std::fs::read_dir(&root_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let sub = p.join("CustomRibbonTabs");
                if sub.is_dir() {
                    custom_tabs_dirs.push(sub);
                }
            }
        }
    }

    let mut ribbon_config_dirs = Vec::new();
    let versions = root_dir.join("Versions");
    if let Ok(entries) = std::fs::read_dir(&versions) {
        let mut candidates: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let rc = entry.path().join("RibbonConfig");
            if rc.is_dir() {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                candidates.push((mtime, rc));
            }
        }
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        if let Some((_, latest)) = candidates.into_iter().next() {
            ribbon_config_dirs.push(latest);
        }
    }

    if settings_xmls.is_empty()
        && custom_tabs_dirs.is_empty()
        && ribbon_config_dirs.is_empty()
        && wine_user_reg.is_none()
        && macos_plist.is_none()
    {
        return None;
    }

    Some(DetectedStudioSource {
        label,
        root_dir,
        settings_xmls,
        custom_tabs_dirs,
        ribbon_config_dirs,
        wine_user_reg,
        macos_plist,
    })
}

#[cfg(target_arch = "wasm32")]
fn scan_detected_source(_src: &DetectedStudioSource) -> ImportPreview {
    ImportPreview::default()
}

#[cfg(not(target_arch = "wasm32"))]
fn scan_detected_source(src: &DetectedStudioSource) -> ImportPreview {
    let mut preview = ImportPreview::default();
    let mut seen_settings: HashSet<(String, String)> = HashSet::new();

    for xml_path in &src.settings_xmls {
        match std::fs::read_to_string(xml_path) {
            Ok(text) => {
                preview.sources_read.push(xml_path.display().to_string());
                let parsed = parse_studio_settings_xml(&text);
                for (cls, prop, val) in parsed {
                    if seen_settings.insert((cls.clone(), prop.clone())) {
                        preview.studio_settings.push((cls, prop, val));
                    }
                }
            }
            Err(e) => preview.warnings.push(format!("Could not read {}: {e}", xml_path.display())),
        }
    }

    if let Some(reg_path) = &src.wine_user_reg {
        if let Ok(text) = std::fs::read_to_string(reg_path) {
            let reg = parse_wine_user_reg(&text);
            if reg.theme.is_some() || reg.move_snap.is_some() || reg.rotate_snap.is_some() {
                preview.sources_read.push(reg_path.display().to_string());
            }
            if preview.theme.is_none() {
                preview.theme = reg.theme;
            }
            if preview.move_snap.is_none() {
                preview.move_snap = reg.move_snap;
            }
            if preview.rotate_snap.is_none() {
                preview.rotate_snap = reg.rotate_snap;
            }
        }
    }

    if let Some(plist_path) = &src.macos_plist {
        if let Ok(text) = std::fs::read_to_string(plist_path) {
            let pl = parse_macos_plist_xml(&text);
            if pl.theme.is_some() || pl.move_snap.is_some() || pl.rotate_snap.is_some() {
                preview.sources_read.push(plist_path.display().to_string());
            }
            if preview.theme.is_none() {
                preview.theme = pl.theme;
            }
            if preview.move_snap.is_none() {
                preview.move_snap = pl.move_snap;
            }
            if preview.rotate_snap.is_none() {
                preview.rotate_snap = pl.rotate_snap;
            }
        }
    }

    // Prefer user-customized tabs (`CustomRibbonTabs/*.json`), falling back to
    // Studio's `RibbonConfig/*.json` only if no user custom tabs exist.
    let tab_dirs = if !src.custom_tabs_dirs.is_empty() {
        &src.custom_tabs_dirs
    } else {
        &src.ribbon_config_dirs
    };
    let mut seen_tab_names: HashSet<String> = HashSet::new();
    for dir in tab_dirs {
        collect_ribbon_tabs_from_dir(dir, &mut preview, &mut seen_tab_names);
    }

    // Derive Theme from imported Studio.Theme enum if not already set from registry/plist.
    if preview.theme.is_none() {
        for (cls, prop, val) in &preview.studio_settings {
            if cls == "Studio" && prop == "Theme" {
                if let Val::Enum(v) = val {
                    preview.theme = match *v {
                        1 => Some("Light".into()),
                        2 => Some("Dark".into()),
                        _ => None,
                    };
                }
            }
        }
    }

    preview
}

#[cfg(target_arch = "wasm32")]
fn scan_custom_path(_path: &Path) -> ImportPreview {
    ImportPreview::default()
}

#[cfg(not(target_arch = "wasm32"))]
fn scan_custom_path(path: &Path) -> ImportPreview {
    if path.is_dir() {
        if let Some(src) = build_source_from_roblox_dir(
            path.display().to_string(),
            path.to_path_buf(),
            None,
            None,
        ) {
            return scan_detected_source(&src);
        }
        // Directory directly containing *.json custom tab files.
        let mut preview = ImportPreview::default();
        let mut seen = HashSet::new();
        collect_ribbon_tabs_from_dir(path, &mut preview, &mut seen);
        return preview;
    }

    let mut preview = ImportPreview::default();
    let Ok(text) = std::fs::read_to_string(path) else {
        preview.warnings.push(format!("Could not read {}", path.display()));
        return preview;
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "xml" => {
            preview.sources_read.push(path.display().to_string());
            preview.studio_settings = parse_studio_settings_xml(&text);
        }
        "json" => {
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("CustomTab");
            if let Some(tab) = parse_custom_ribbon_tab_json(id, &text) {
                preview.sources_read.push(path.display().to_string());
                preview.custom_tabs.push(tab);
            } else {
                preview.warnings.push(format!("{} is not a recognized Studio ribbon tab JSON.", path.display()));
            }
        }
        "plist" => {
            let pl = parse_macos_plist_xml(&text);
            preview.theme = pl.theme;
            preview.move_snap = pl.move_snap;
            preview.rotate_snap = pl.rotate_snap;
            preview.sources_read.push(path.display().to_string());
        }
        "reg" => {
            let reg = parse_wine_user_reg(&text);
            preview.theme = reg.theme;
            preview.move_snap = reg.move_snap;
            preview.rotate_snap = reg.rotate_snap;
            preview.sources_read.push(path.display().to_string());
        }
        _ => {
            preview.warnings.push(format!("Unsupported file type: {}", path.display()));
        }
    }
    preview
}

#[cfg(not(target_arch = "wasm32"))]
fn collect_ribbon_tabs_from_dir(
    dir: &Path,
    preview: &mut ImportPreview,
    seen_tab_names: &mut HashSet<String>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        })
        .collect();
    files.sort();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("Tab");
        if let Some(tab) = parse_custom_ribbon_tab_json(stem, &text) {
            if seen_tab_names.insert(tab.name.to_ascii_lowercase()) {
                preview.sources_read.push(file.display().to_string());
                preview.custom_tabs.push(tab);
            }
        }
    }
}

// ------------------------------------------------------------------ parsers

#[derive(Debug, Default, PartialEq)]
pub struct ExtraPrefs {
    pub theme: Option<String>,
    pub move_snap: Option<f32>,
    pub rotate_snap: Option<f32>,
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Extracts an XML attribute value `attr="..."` from a tag header slice.
fn xml_attr<'a>(tag_header: &'a str, attr: &str) -> Option<&'a str> {
    let needle = format!("{attr}=\"");
    let start = tag_header.find(&needle)? + needle.len();
    let end = tag_header[start..].find('"')?;
    Some(&tag_header[start..start + end])
}

/// Maps Studio XML class/property name aliases onto Rustudio's `studio_settings::DEFS`.
fn resolve_studio_def(class: &str, prop: &str) -> Option<&'static studio_settings::Def> {
    let norm_class = match class {
        "UserGameSettings" => "Studio",
        other => other,
    };
    if let Some(i) = studio_settings::index(norm_class, prop) {
        return Some(&DEFS[i]);
    }
    let alias = match (norm_class, prop) {
        ("Studio", "CameraSpeed") => Some(("Studio", "Camera Speed")),
        ("Studio", "CameraPanSpeed") => Some(("Studio", "Camera Pan Speed")),
        ("Studio", "CameraShiftSpeed") => Some(("Studio", "Camera Shift Speed")),
        ("Studio", "CameraMouseWheelSpeed") => Some(("Studio", "Camera Mouse Wheel Speed")),
        ("Studio", "CameraZoomToMousePosition") => Some(("Studio", "Camera Zoom to Mouse Position")),
        ("Studio", "TabWidth") => Some(("Studio", "Tab Width")),
        ("Studio", "IndentUsingSpaces") => Some(("Studio", "Indent Using Spaces")),
        ("Studio", "TextWrapping") => Some(("Studio", "Text Wrapping")),
        ("Studio", "AutoIndentRule") => Some(("Studio", "Auto Indent Rule")),
        ("Studio", "FormatOnType") => Some(("Studio", "Format On Type")),
        ("Studio", "AutoCleanEmptyLine") => Some(("Studio", "Auto Clean Empty Line")),
        ("Studio", "MainVolume") => Some(("Studio", "Main Volume")),
        ("Studio", "MaximumOutputLines") => Some(("Studio", "Maximum Output Lines")),
        ("Studio", "ScriptTimeoutLength") => Some(("Studio", "Script Timeout Length")),
        ("Studio", "ClearOutputOnStart") => Some(("Studio", "Clear Output On Start")),
        ("Studio", "UITheme") | ("Studio", "Theme") => Some(("Studio", "Theme")),
        ("RenderSettings", "QualityLevel") => Some(("RenderSettings", "EditQualityLevel")),
        _ => None,
    };
    alias
        .and_then(|(c, p)| studio_settings::index(c, p))
        .map(|i| &DEFS[i])
}

fn parse_xml_color3(body: &str) -> Option<[f32; 3]> {
    let trimmed = body.trim();
    if let Ok(packed) = trimmed.parse::<u32>() {
        let r = ((packed >> 16) & 0xFF) as f32 / 255.0;
        let g = ((packed >> 8) & 0xFF) as f32 / 255.0;
        let b = (packed & 0xFF) as f32 / 255.0;
        return Some([r, g, b]);
    }
    let extract = |tag: &str| -> Option<f32> {
        let open = format!("<{tag}>");
        let close = format!("</{tag}>");
        let s = body.find(&open)? + open.len();
        let e = body[s..].find(&close)?;
        body[s..s + e].trim().parse::<f32>().ok().filter(|v| v.is_finite())
    };
    Some([extract("R")?, extract("G")?, extract("B")?])
}

fn parse_studio_font_str(raw: &str) -> Option<(String, f64)> {
    // Studio writes Qt QFont strings like "Fira Mono,10,-1,5,50,0,0,0,0,0" or "Consolas,11,..."
    let mut parts = raw.split(',');
    let fam = parts.next()?.trim();
    let pt: f64 = parts.next()?.trim().parse().ok()?;
    if fam.is_empty() || !pt.is_finite() || !(6.0..=72.0).contains(&pt) {
        return None;
    }
    Some((fam.to_string(), pt))
}

fn convert_xml_prop(def: &studio_settings::Def, tag: &str, body: &str) -> Option<Val> {
    let text = unescape_xml(body.trim());
    match def.kind {
        Kind::Bool => match text.to_ascii_lowercase().as_str() {
            "true" | "1" => Some(Val::Bool(true)),
            "false" | "0" => Some(Val::Bool(false)),
            _ => None,
        },
        Kind::Int | Kind::Float => text.parse::<f64>().ok().filter(|v| v.is_finite()).map(Val::Num),
        Kind::Enum(_, items) => {
            if let Ok(num) = text.parse::<u32>() {
                items.iter().any(|(_, v, _)| *v == num).then_some(Val::Enum(num))
            } else {
                items
                    .iter()
                    .find(|(name, _, disp)| {
                        name.eq_ignore_ascii_case(&text) || disp.eq_ignore_ascii_case(&text)
                    })
                    .map(|(_, v, _)| Val::Enum(*v))
            }
        }
        Kind::Color => parse_xml_color3(body).map(Val::Color),
        Kind::Font => parse_studio_font_str(&text).map(|(f, pt)| Val::Font(f, pt)),
        Kind::Str | Kind::Dir if matches!(tag, "string" | "ProtectedString") => Some(Val::Str(text)),
        _ => None,
    }
}

/// Parses Roblox Studio's `GlobalSettings_13.xml` / `GlobalBasicSettings_13_Studio.xml`
/// `<Item class="..."><Properties>...</Properties></Item>` blocks into validated
/// `(class, prop, Val)` settings.
pub fn parse_studio_settings_xml(xml: &str) -> Vec<(String, String, Val)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = xml;

    while let Some(item_start) = rest.find("<Item ") {
        let after_item = &rest[item_start + 6..];
        let Some(tag_end) = after_item.find('>') else { break };
        let item_header = &after_item[..tag_end];
        let class = xml_attr(item_header, "class").unwrap_or("");
        rest = &after_item[tag_end + 1..];

        // Find the immediate <Properties>...</Properties> before any nested <Item or </Item>.
        let Some(props_open) = rest.find("<Properties>") else { continue };
        let next_item = rest.find("<Item ").unwrap_or(usize::MAX);
        let item_close = rest.find("</Item>").unwrap_or(usize::MAX);
        if props_open > next_item || props_open > item_close {
            continue;
        }
        let props_body_start = props_open + "<Properties>".len();
        let Some(props_close_rel) = rest[props_body_start..].find("</Properties>") else { break };
        let props_block = &rest[props_body_start..props_body_start + props_close_rel];
        rest = &rest[props_body_start + props_close_rel + "</Properties>".len()..];

        let mut p = props_block;
        while let Some(lt) = p.find('<') {
            p = &p[lt + 1..];
            if p.starts_with('/') || p.starts_with('!') || p.starts_with('?') {
                if let Some(gt) = p.find('>') {
                    p = &p[gt + 1..];
                }
                continue;
            }
            let Some(gt) = p.find('>') else { break };
            let header = &p[..gt];
            let self_closing = header.ends_with('/');
            let tag_name = header.split_whitespace().next().unwrap_or("");
            p = &p[gt + 1..];
            if self_closing || tag_name.is_empty() {
                continue;
            }
            let close_tag = format!("</{tag_name}>");
            let Some(end_idx) = p.find(&close_tag) else { continue };
            let body = &p[..end_idx];
            p = &p[end_idx + close_tag.len()..];

            let Some(prop_name_raw) = xml_attr(header, "name") else { continue };
            let prop_name = unescape_xml(prop_name_raw);
            let Some(def) = resolve_studio_def(class, &prop_name) else { continue };
            if matches!(def.kind, Kind::ReadOnly) {
                continue;
            }
            if let Some(val) = convert_xml_prop(def, tag_name, body) {
                if seen.insert((def.class, def.prop)) {
                    out.push((def.class.to_string(), def.prop.to_string(), val));
                }
            }
        }
    }

    out
}

/// Parses safe UI preferences from a Wine/Vinegar `user.reg` under
/// `[Software\\Roblox\\RobloxStudio]`. Never reads credentials or tokens.
pub fn parse_wine_user_reg(reg: &str) -> ExtraPrefs {
    let mut prefs = ExtraPrefs::default();
    let mut in_studio_section = false;
    for line in reg.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let lower = trimmed.to_ascii_lowercase();
            in_studio_section = lower.contains("software\\\\roblox\\\\robloxstudio")
                && !lower.contains("auth")
                && !lower.contains("cookie")
                && !lower.contains("credential");
            continue;
        }
        if !in_studio_section {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else { continue };
        let key = k.trim().trim_matches('"');
        let val = v.trim().trim_matches('"');
        if key.eq_ignore_ascii_case("Theme") || key.eq_ignore_ascii_case("UITheme") {
            if val.eq_ignore_ascii_case("Dark") {
                prefs.theme = Some("Dark".into());
            } else if val.eq_ignore_ascii_case("Light") {
                prefs.theme = Some("Light".into());
            }
        } else if key.eq_ignore_ascii_case("MoveGridSize") || key.eq_ignore_ascii_case("GridSize") {
            if let Ok(n) = val.parse::<f32>() {
                if n.is_finite() && n > 0.0 && n <= 1000.0 {
                    prefs.move_snap = Some(n);
                }
            }
        } else if key.eq_ignore_ascii_case("RotateGridSize") || key.eq_ignore_ascii_case("RotateIncrement") {
            if let Ok(n) = val.parse::<f32>() {
                if n.is_finite() && n > 0.0 && n <= 360.0 {
                    prefs.rotate_snap = Some(n);
                }
            }
        }
    }
    prefs
}

/// Parses safe UI preferences from an XML macOS `com.roblox.RobloxStudio.plist`.
pub fn parse_macos_plist_xml(plist: &str) -> ExtraPrefs {
    let mut prefs = ExtraPrefs::default();
    let mut rest = plist;
    while let Some(ks) = rest.find("<key>") {
        let after = &rest[ks + 5..];
        let Some(ke) = after.find("</key>") else { break };
        let key = after[..ke].trim();
        rest = &after[ke + 6..];
        let trimmed = rest.trim_start();
        let next_val = if let Some(s) = trimmed.strip_prefix("<string>") {
            s.find("</string>").map(|e| s[..e].trim())
        } else if let Some(s) = trimmed.strip_prefix("<real>") {
            s.find("</real>").map(|e| s[..e].trim())
        } else if let Some(s) = trimmed.strip_prefix("<integer>") {
            s.find("</integer>").map(|e| s[..e].trim())
        } else {
            None
        };
        let Some(val) = next_val else { continue };
        if key.eq_ignore_ascii_case("Theme") || key.eq_ignore_ascii_case("Studio.Theme") {
            if val.eq_ignore_ascii_case("Dark") {
                prefs.theme = Some("Dark".into());
            } else if val.eq_ignore_ascii_case("Light") {
                prefs.theme = Some("Light".into());
            }
        } else if key.eq_ignore_ascii_case("MoveGridSize") || key.eq_ignore_ascii_case("GridSize") {
            if let Ok(n) = val.parse::<f32>() {
                if n.is_finite() && n > 0.0 && n <= 1000.0 {
                    prefs.move_snap = Some(n);
                }
            }
        } else if key.eq_ignore_ascii_case("RotateGridSize") {
            if let Ok(n) = val.parse::<f32>() {
                if n.is_finite() && n > 0.0 && n <= 360.0 {
                    prefs.rotate_snap = Some(n);
                }
            }
        }
    }
    prefs
}

fn friendly_control_label(raw_id: &str) -> String {
    let base = raw_id
        .trim_end_matches("IconButton")
        .trim_end_matches("SplitButton")
        .trim_end_matches("Button")
        .trim();
    if base.is_empty() {
        raw_id.to_string()
    } else {
        base.to_string()
    }
}

/// Parses a Next-Gen Roblox Studio ribbon tab JSON (`CustomRibbonTabs/*.json` or `RibbonConfig/*.json`).
pub fn parse_custom_ribbon_tab_json(id: &str, json_text: &str) -> Option<CustomRibbonTab> {
    let root: serde_json::Value = serde_json::from_str(json_text).ok()?;
    let obj = root.as_object()?;
    let name = obj
        .get("Name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| id.to_string());
    let controls_arr = obj.get("Controls").and_then(|v| v.as_array())?;

    let mut controls = Vec::new();
    for item in controls_arr {
        let Some(cobj) = item.as_object() else { continue };
        let cid = cobj.get("Id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let kind = cobj.get("Type").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if kind.eq_ignore_ascii_case("Row") {
            // Flatten nested Row controls if present.
            if let Some(children) = cobj.get("Children").and_then(|v| v.as_array()) {
                for ch in children {
                    if let Some(ch_obj) = ch.as_object() {
                        push_json_control(ch_obj, &mut controls);
                    }
                }
            }
            continue;
        }
        if cid.is_empty() && kind.is_empty() {
            continue;
        }
        push_json_control(cobj, &mut controls);
    }
    if controls.is_empty() {
        return None;
    }
    Some(CustomRibbonTab {
        id: id.to_string(),
        name,
        controls,
    })
}

fn push_json_control(
    cobj: &serde_json::Map<String, serde_json::Value>,
    out: &mut Vec<CustomRibbonControl>,
) {
    let cid = cobj.get("Id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let kind = cobj.get("Type").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let action_obj = cobj.get("Action").and_then(|v| v.as_object());
    let action_plugin = action_obj
        .and_then(|a| a.get("PluginId"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let action_item = action_obj
        .and_then(|a| a.get("ItemId"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let setting_item = cobj
        .get("Setting")
        .and_then(|v| v.as_object())
        .and_then(|s| s.get("ItemId"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let label_src = action_item
        .as_deref()
        .or(setting_item.as_deref())
        .unwrap_or(cid.as_str());
    let label = friendly_control_label(label_src);
    out.push(CustomRibbonControl {
        id: cid,
        kind,
        action_plugin,
        action_item,
        setting_item,
        label,
    });
}

// ------------------------------------------------------------------ apply + UI

/// Applies the chosen subsets of `preview` to Rustudio's settings, theme, snap
/// state, and custom ribbon tabs.
pub fn apply_import(
    ed: &mut crate::app::Editor,
    preview: &ImportPreview,
    import_settings: bool,
    import_theme: bool,
    import_snap: bool,
    import_tabs: bool,
) -> ImportSummary {
    let mut summary = ImportSummary::default();

    if import_settings {
        for (cls, prop, val) in &preview.studio_settings {
            if studio_settings::set(cls, prop, val.clone()) {
                summary.settings_applied += 1;
            }
        }
        studio_settings::flush();
    }

    if import_theme {
        if let Some(theme_name) = &preview.theme {
            let target_id = if theme_name.eq_ignore_ascii_case("Light") {
                rustudio_addons::STUDIO_LIGHT_THEME_ID
            } else {
                rustudio_addons::DEFAULT_UI_THEME_ID
            };
            if crate::addons::select_ui_theme(target_id) {
                summary.theme_applied = Some(theme_name.clone());
            }
        }
    }

    if import_snap {
        if let Some(mv) = preview.move_snap {
            ed.game.move_inc = mv;
            summary.snap_applied = true;
        }
        if let Some(rot) = preview.rotate_snap {
            ed.game.rotate_inc = rot;
            summary.snap_applied = true;
        }
    }

    if import_tabs && !preview.custom_tabs.is_empty() {
        for tab in &preview.custom_tabs {
            if let Some(existing) = ed
                .ui
                .custom_tabs
                .iter_mut()
                .find(|t| t.name.eq_ignore_ascii_case(&tab.name))
            {
                *existing = tab.clone();
            } else {
                ed.ui.custom_tabs.push(tab.clone());
            }
            summary.tabs_imported += 1;
        }
    }

    if summary.settings_applied > 0
        || summary.theme_applied.is_some()
        || summary.snap_applied
        || summary.tabs_imported > 0
    {
        ed.ui.layout_dirty = true;
    }

    summary
}

impl crate::app::Editor {
    /// Renders the `File > Import Studio Settings…` modal when open.
    pub fn studio_import_ui(&mut self, ctx: &egui::Context) {
        if !self.ui.studio_import.open {
            return;
        }
        if !self.ui.studio_import.scanned {
            self.ui.studio_import.rescan();
        }
        let mut open = self.ui.studio_import.open;
        let mut close_clicked = false;
        let mut do_import = false;
        let mut rescan = false;
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios", target_os = "android")))]
        let mut browse_folder = false;
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios", target_os = "android")))]
        let mut browse_file = false;
        let mut new_selected = self.ui.studio_import.selected;
        let mut clear_custom = false;

        let screen = ctx.content_rect();
        let touch = rustudio_core::rustudio_settings::touch_device();
        let mut win = egui::Window::new("Import Roblox Studio Settings")
            .id(egui::Id::new("import_studio_settings_dialog"))
            .collapsible(false)
            .resizable(false)
            .constrain_to(screen.shrink(12.0))
            .fixed_size(egui::vec2(480.0, 0.0))
            .open(&mut open);
        win = if touch {
            win.anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        } else {
            win.pivot(egui::Align2::CENTER_CENTER).default_pos(screen.center())
        };
        win.show(ctx, |ui| {

                ui.label(
                    egui::RichText::new(
                        "Import editor preferences, theme, snapping, and custom Studio tool tabs. Cookies and login tokens are never read.",
                    )
                    .small()
                    .color(rustudio_engine::theme::text_dim()),
                );
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    ui.label("Source:");
                    let selected_label = if let Some(p) = &self.ui.studio_import.custom_path {
                        p.display().to_string()
                    } else if let Some(src) = self.ui.studio_import.detected.get(self.ui.studio_import.selected) {
                        src.label.clone()
                    } else {
                        "No Studio installation detected".to_string()
                    };
                    egui::ComboBox::from_id_salt("studio_import_source")
                        .width(260.0)
                        .selected_text(selected_label)
                        .show_ui(ui, |ui| {
                            for (i, src) in self.ui.studio_import.detected.iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        self.ui.studio_import.custom_path.is_none()
                                            && self.ui.studio_import.selected == i,
                                        &src.label,
                                    )
                                    .clicked()
                                {
                                    new_selected = i;
                                    clear_custom = true;
                                }
                            }
                        });
                    if ui.button("Refresh").clicked() {
                        rescan = true;
                    }
                });

                #[cfg(not(any(target_arch = "wasm32", target_os = "ios", target_os = "android")))]
                {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Browse Roblox Folder…").clicked() {
                            browse_folder = true;
                        }
                        if ui.button("Browse XML / JSON File…").clicked() {
                            browse_file = true;
                        }
                    });
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                let p = &self.ui.studio_import.preview;
                let n_settings = p.studio_settings.len();
                let n_tabs = p.custom_tabs.len();
                let theme_lbl = p
                    .theme
                    .as_deref()
                    .map(|t| format!("Theme ({t})"))
                    .unwrap_or_else(|| "Theme (not found)".to_string());
                let snap_found = p.move_snap.is_some() || p.rotate_snap.is_some();

                ui.add_enabled(
                    n_settings > 0,
                    egui::Checkbox::new(
                        &mut self.ui.studio_import.import_settings,
                        format!("Editor, Script Editor & Rendering Settings ({n_settings} found)"),
                    ),
                );
                ui.add_enabled(
                    p.theme.is_some(),
                    egui::Checkbox::new(&mut self.ui.studio_import.import_theme, theme_lbl),
                );
                ui.add_enabled(
                    snap_found,
                    egui::Checkbox::new(
                        &mut self.ui.studio_import.import_snap,
                        if snap_found {
                            format!(
                                "Grid & Snap Increments (Move: {}, Rotate: {})",
                                p.move_snap.map_or("—".into(), |v| format!("{v}")),
                                p.rotate_snap.map_or("—".into(), |v| format!("{v}°")),
                            )
                        } else {
                            "Grid & Snap Increments (not found)".to_string()
                        },
                    ),
                );
                ui.add_enabled(
                    n_tabs > 0,
                    egui::Checkbox::new(
                        &mut self.ui.studio_import.import_tabs,
                        format!("Studio Tool Tabs ({n_tabs} found)"),
                    ),
                );

                if !p.custom_tabs.is_empty() {
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                        for tab in &p.custom_tabs {
                            let mapped = tab
                                .controls
                                .iter()
                                .filter(|c| matches!(map_studio_control(c), MappedControl::Action { .. }))
                                .count();
                            let total = tab
                                .controls
                                .iter()
                                .filter(|c| !matches!(map_studio_control(c), MappedControl::Separator))
                                .count();
                            ui.label(
                                egui::RichText::new(format!("  • {} ({mapped}/{total} mapped tools)", tab.name))
                                    .small()
                                    .color(rustudio_engine::theme::text_dim()),
                            );
                        }
                    });
                }

                for w in &p.warnings {
                    ui.colored_label(egui::Color32::from_rgb(235, 165, 80), w);
                }

                if let Some(status) = &self.ui.studio_import.status {
                    ui.add_space(6.0);
                    ui.colored_label(egui::Color32::from_rgb(100, 210, 130), status);
                }

                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can_import = !self.ui.studio_import.preview.is_empty()
                        && ((self.ui.studio_import.import_settings && n_settings > 0)
                            || (self.ui.studio_import.import_theme && p.theme.is_some())
                            || (self.ui.studio_import.import_snap && snap_found)
                            || (self.ui.studio_import.import_tabs && n_tabs > 0));
                    if ui
                        .add_enabled(can_import, egui::Button::new("Import Selected"))
                        .clicked()
                    {
                        do_import = true;
                    }
                    if ui.button("Close").clicked() {
                        close_clicked = true;
                    }
                });
            });

        self.ui.studio_import.open = open && !close_clicked;

        if clear_custom || new_selected != self.ui.studio_import.selected {
            self.ui.studio_import.custom_path = None;
            self.ui.studio_import.selected = new_selected;
            self.ui.studio_import.status = None;
            self.ui.studio_import.rebuild_preview();
        }
        if rescan {
            self.ui.studio_import.custom_path = None;
            self.ui.studio_import.status = None;
            self.ui.studio_import.rescan();
        }

        #[cfg(not(any(target_arch = "wasm32", target_os = "ios", target_os = "android")))]
        {
            if browse_folder {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Select Roblox Studio Settings or CustomRibbonTabs Folder")
                    .pick_folder()
                {
                    self.ui.studio_import.custom_path = Some(dir);
                    self.ui.studio_import.status = None;
                    self.ui.studio_import.rebuild_preview();
                }
            }
            if browse_file {
                if let Some(file) = rfd::FileDialog::new()
                    .set_title("Select Roblox Studio Settings XML or Custom Tab JSON")
                    .add_filter("Roblox Studio Settings", &["xml", "json", "plist", "reg"])
                    .pick_file()
                {
                    self.ui.studio_import.custom_path = Some(file);
                    self.ui.studio_import.status = None;
                    self.ui.studio_import.rebuild_preview();
                }
            }
        }

        if do_import {
            let preview = self.ui.studio_import.preview.clone();
            let imp_settings = self.ui.studio_import.import_settings;
            let imp_theme = self.ui.studio_import.import_theme;
            let imp_snap = self.ui.studio_import.import_snap;
            let imp_tabs = self.ui.studio_import.import_tabs;
            let summary = apply_import(self, &preview, imp_settings, imp_theme, imp_snap, imp_tabs);
            let mut parts = Vec::new();
            if summary.settings_applied > 0 {
                parts.push(format!("{} settings", summary.settings_applied));
            }
            if let Some(t) = &summary.theme_applied {
                parts.push(format!("{t} theme"));
            }
            if summary.snap_applied {
                parts.push("grid/snap increments".into());
            }
            if summary.tabs_imported > 0 {
                parts.push(format!("{} tool tab(s)", summary.tabs_imported));
            }
            self.ui.studio_import.status = Some(if parts.is_empty() {
                "Settings already matched imported values.".into()
            } else {
                format!("Imported {}.", parts.join(", "))
            });
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_global_settings_xml_extracts_studio_and_rendering_values() {
        let xml = r#"<roblox version="4">
  <Item class="Studio">
    <Properties>
      <float name="Camera Speed">3.25</float>
      <int name="Tab Width">2</int>
      <bool name="Indent Using Spaces">true</bool>
      <bool name="Text Wrapping">true</bool>
      <string name="Font">JetBrains Mono,12,-1,5,50,0,0,0,0,0</string>
      <token name="Theme">1</token>
    </Properties>
  </Item>
  <Item class="RenderSettings">
    <Properties>
      <token name="EditQualityLevel">15</token>
      <token name="FrameRateManager">2</token>
      <int name="AutoFRMLevel">18</int>
      <bool name="ShowBoundingBoxes">true</bool>
    </Properties>
  </Item>
</roblox>"#;
        let parsed = parse_studio_settings_xml(xml);
        let find = |c: &str, p: &str| {
            parsed
                .iter()
                .find(|(cls, prop, _)| cls == c && prop == p)
                .map(|(_, _, v)| v.clone())
        };
        assert_eq!(find("Studio", "Camera Speed"), Some(Val::Num(3.25)));
        assert_eq!(find("Studio", "Tab Width"), Some(Val::Num(2.0)));
        assert_eq!(find("Studio", "Indent Using Spaces"), Some(Val::Bool(true)));
        assert_eq!(find("Studio", "Text Wrapping"), Some(Val::Bool(true)));
        assert_eq!(find("Studio", "Font"), Some(Val::Font("JetBrains Mono".into(), 12.0)));
        assert_eq!(find("Studio", "Theme"), Some(Val::Enum(1)));
        assert_eq!(find("RenderSettings", "EditQualityLevel"), Some(Val::Enum(15)));
        assert_eq!(find("RenderSettings", "FrameRateManager"), Some(Val::Enum(2)));
        assert_eq!(find("RenderSettings", "AutoFRMLevel"), Some(Val::Num(18.0)));
        assert_eq!(find("RenderSettings", "ShowBoundingBoxes"), Some(Val::Bool(true)));
    }

    #[test]
    fn parse_wine_reg_and_macos_plist_ignore_auth_and_read_theme_and_snap() {
        let reg = r#"
[Software\\Roblox\\RobloxStudio\\Auth]
"Theme"="Light"
[Software\\Roblox\\RobloxStudio]
"Theme"="Dark"
"MoveGridSize"="0.5"
"RotateGridSize"="15"
"#;
        let r = parse_wine_user_reg(reg);
        assert_eq!(r.theme.as_deref(), Some("Dark"));
        assert_eq!(r.move_snap, Some(0.5));
        assert_eq!(r.rotate_snap, Some(15.0));

        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>Theme</key><string>Light</string>
  <key>MoveGridSize</key><real>0.25</real>
  <key>RotateGridSize</key><integer>45</integer>
</dict></plist>"#;
        let pl = parse_macos_plist_xml(plist);
        assert_eq!(pl.theme.as_deref(), Some("Light"));
        assert_eq!(pl.move_snap, Some(0.25));
        assert_eq!(pl.rotate_snap, Some(45.0));
    }

    #[test]
    fn parse_custom_ribbon_tab_json_and_map_controls() {
        let json = r#"{
  "Name": "My Build Tab",
  "Controls": [
    { "Id": "SelectIconButton", "Type": "IconButton", "Action": { "PluginId": "BuilderTools", "ItemId": "Select" } },
    { "Id": "MoveIconButton", "Type": "IconButton", "Action": { "PluginId": "BuilderTools", "ItemId": "Move" } },
    { "Type": "Separator" },
    { "Id": "PartSplitButton", "Type": "SplitButton", "Action": { "PluginId": "BuilderTools", "ItemId": "Part" } },
    { "Id": "AnchorIconButton", "Type": "IconButton", "Action": { "PluginId": "BuilderTools", "ItemId": "Anchor" } },
    { "Id": "SomeVendorThing", "Type": "IconButton" }
  ]
}"#;
        let tab = parse_custom_ribbon_tab_json("MyBuildTab", json).expect("valid tab");
        assert_eq!(tab.name, "My Build Tab");
        assert_eq!(tab.controls.len(), 6);
        assert!(matches!(
            map_studio_control(&tab.controls[0]),
            MappedControl::Action { action: "tool_select", .. }
        ));
        assert!(matches!(
            map_studio_control(&tab.controls[1]),
            MappedControl::Action { action: "tool_move", .. }
        ));
        assert_eq!(map_studio_control(&tab.controls[2]), MappedControl::Separator);
        assert!(matches!(
            map_studio_control(&tab.controls[3]),
            MappedControl::Action { action: "part", .. }
        ));
        assert!(matches!(
            map_studio_control(&tab.controls[4]),
            MappedControl::Action { action: "anchor", .. }
        ));
        assert_eq!(map_studio_control(&tab.controls[5]), MappedControl::Unmapped);

        // Apply custom tab into an Editor and verify deduplication on re-import.
        let ctx = egui::Context::default();
        let mut harness = crate::app::Harness::test_empty();
        harness.no_plugins = true;
        harness.no_addons = true;
        let mut app = crate::app::RustudioApp::new_in(&ctx, None, None, None, harness, false);
        let ed = &mut app.ed;
        let preview = ImportPreview {
            move_snap: Some(0.5),
            rotate_snap: Some(15.0),
            custom_tabs: vec![tab.clone()],
            ..Default::default()
        };
        let s1 = apply_import(ed, &preview, false, false, true, true);
        assert!(s1.snap_applied);
        assert_eq!(s1.tabs_imported, 1);
        assert_eq!(ed.game.move_inc, 0.5);
        assert_eq!(ed.game.rotate_inc, 15.0);
        assert_eq!(ed.ui.custom_tabs.len(), 1);
        // Re-importing same tab name updates in place rather than duplicating.
        let _ = apply_import(ed, &preview, false, false, false, true);
        assert_eq!(ed.ui.custom_tabs.len(), 1);
    }
}
