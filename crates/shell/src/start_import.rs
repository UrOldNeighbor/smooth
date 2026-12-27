//! Import the pinned area of the standard Windows 11 Start menu into Smooth's
//! Start grid. Windows' file is only read; Smooth keeps its own backup and can
//! undo the last import.
use crate::app::App;
use crate::state::*;
use crate::views::start;
use crate::views::topic;
use smooth_core::config::{normalize_start_items, StartFolder, StartItem};
use smooth_core::i18n::{plural, tr};
use smooth_platform as os;
use std::collections::HashSet;
use std::path::PathBuf;

const BACKUP_NAME: &str = "config-before-start-import.toml";
const UNDO_NAME: &str = "start-import-undo.json";

const PL_APPS: [&str; 3] = ["aplikacja", "aplikacje", "aplikacji"];
const RU_APPS: [&str; 3] = ["приложение", "приложения", "приложений"];
const PL_FOLDERS: [&str; 3] = ["folder", "foldery", "folderów"];
const RU_FOLDERS: [&str; 3] = ["папка", "папки", "папок"];

pub fn backup_path() -> PathBuf {
    os::util::data_dir().join(BACKUP_NAME)
}

pub fn undo_path() -> PathBuf {
    os::util::data_dir().join(UNDO_NAME)
}

fn count_items(items: &[StartItem]) -> (usize, usize) {
    let mut apps = 0;
    let mut folders = 0;
    for item in items {
        match item {
            StartItem::App(_) => apps += 1,
            StartItem::Folder(folder) => {
                folders += 1;
                apps += folder.apps.len();
            }
        }
    }
    (apps, folders)
}

fn apps_text(n: usize) -> String {
    plural(n as u64, "app", "apps", PL_APPS, RU_APPS)
}
fn folders_text(n: usize) -> String {
    plural(n as u64, "folder", "folders", PL_FOLDERS, RU_FOLDERS)
}

fn skipped_lines(duplicates: usize, skipped: &[String]) -> String {
    let mut out = String::new();
    if duplicates > 0 {
        out.push_str(&format!("\n{}: {duplicates}", tr("Duplicates skipped")));
    }
    if !skipped.is_empty() {
        out.push_str(&format!("\n{}: {}", tr("Skipped"), skipped.join(", ")));
    }
    out
}

/// Text shown while choosing replace or merge.
pub fn plan_summary(plan: &StartImportPlan) -> String {
    format!("{}: {}, {}{}", tr("Found:"), apps_text(plan.apps), folders_text(plan.folders), skipped_lines(plan.duplicates, &plan.skipped))
}

/// Full result shown in settings after an import.
pub fn import_summary(apps: usize, folders: usize, duplicates: usize, skipped: &[String]) -> String {
    format!("{}: {}, {}{}", tr("Imported"), apps_text(apps), folders_text(folders), skipped_lines(duplicates, skipped))
}

/// Short toast text; details stay in settings.
pub fn import_brief(apps: usize, folders: usize, skipped: usize) -> String {
    let mut out = format!("{}, {}", apps_text(apps), folders_text(folders));
    if skipped > 0 {
        out.push_str(&format!(" · {}: {skipped}", tr("Skipped")));
    }
    out
}

fn windows_id(raw: &str) -> &str {
    raw.strip_prefix("W~").or_else(|| raw.strip_prefix("P~")).unwrap_or(raw).trim()
}

/// Resolve a raw Windows Start id to an id Smooth can launch and draw.
fn resolve_id(st: &State, raw: &str) -> Option<String> {
    let id = windows_id(raw);
    if id.is_empty() {
        return None;
    }
    if let Some(app) = st.apps.iter().find(|a| a.id.eq_ignore_ascii_case(id)) {
        return Some(app.id.clone());
    }
    // Apps that Windows pins by a shell id but that Smooth's app list did not
    // enumerate can still be opened through AppsFolder if the shell knows them.
    os::apps::start_id_exists(id).then(|| id.to_string())
}

fn plan_with(layout: &os::start_layout::WindowsStartLayout, resolve: impl Fn(&str) -> Option<String>) -> StartImportPlan {
    let mut items = Vec::new();
    let mut skipped = layout.skipped.clone();
    let mut duplicates = 0usize;
    let mut seen = HashSet::new();
    let mut take = |raw: &str, skipped: &mut Vec<String>| -> Option<String> {
        let Some(id) = resolve(raw) else {
            skipped.push(raw.to_string());
            return None;
        };
        if seen.insert(id.to_lowercase()) {
            Some(id)
        } else {
            duplicates += 1;
            None
        }
    };
    for entry in &layout.items {
        match entry {
            os::start_layout::StartPinned::App(raw) => {
                if let Some(id) = take(raw, &mut skipped) {
                    items.push(StartItem::App(id));
                }
            }
            os::start_layout::StartPinned::Folder { id, name, apps } => {
                let mut resolved = Vec::new();
                for raw in apps {
                    if let Some(app) = take(raw, &mut skipped) {
                        resolved.push(app);
                    }
                }
                if resolved.is_empty() {
                    if apps.is_empty() {
                        skipped.push(format!("{} ({})", if name.is_empty() { "folder" } else { name }, tr("Empty folder")));
                    }
                } else {
                    items.push(StartItem::Folder(StartFolder { id: id.clone(), name: name.clone(), apps: resolved }));
                }
            }
        }
    }
    normalize_start_items(&mut items);
    let (apps, folders) = count_items(&items);
    StartImportPlan { items, apps, folders, skipped, duplicates }
}

/// Read Windows' Start layout and resolve everything that can be launched here.
pub fn build_plan(st: &State) -> Result<StartImportPlan, String> {
    let layout = os::start_layout::read_windows_start()?;
    Ok(plan_with(&layout, |raw| resolve_id(st, raw)))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportStats {
    pub apps: usize,
    pub folders: usize,
    pub duplicates: usize,
}

fn new_with_seen(items: &[StartItem]) -> HashSet<String> {
    let mut seen = HashSet::new();
    for item in items {
        match item {
            StartItem::App(id) => {
                seen.insert(id.to_lowercase());
            }
            StartItem::Folder(folder) => {
                for id in &folder.apps {
                    seen.insert(id.to_lowercase());
                }
            }
        }
    }
    seen
}

fn same_folder_name(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Put the imported items into the grid, either replacing it or appending to it.
pub fn apply_import(existing: &[StartItem], imported: &[StartItem], mode: StartImportMode) -> (Vec<StartItem>, ImportStats) {
    match mode {
        StartImportMode::Replace => {
            let mut out = imported.to_vec();
            normalize_start_items(&mut out);
            let (apps, folders) = count_items(&out);
            (out, ImportStats { apps, folders, duplicates: 0 })
        }
        StartImportMode::Merge => {
            let mut out = existing.to_vec();
            normalize_start_items(&mut out);
            let before = count_items(&out);
            let mut seen = new_with_seen(&out);
            let mut duplicates = 0usize;
            for item in imported {
                match item {
                    StartItem::App(id) => {
                        if seen.insert(id.to_lowercase()) {
                            out.push(StartItem::App(id.clone()));
                        } else {
                            duplicates += 1;
                        }
                    }
                    StartItem::Folder(folder) => {
                        let mut fresh = Vec::new();
                        for id in &folder.apps {
                            if seen.insert(id.to_lowercase()) {
                                fresh.push(id.clone());
                            } else {
                                duplicates += 1;
                            }
                        }
                        if fresh.is_empty() {
                            continue;
                        }
                        // A folder of the same name already in Start takes the new apps,
                        // so merging never makes two folders with the same name.
                        if let Some(StartItem::Folder(same)) = out.iter_mut().find(|item| matches!(item, StartItem::Folder(f) if same_folder_name(&f.name, &folder.name))) {
                            same.apps.extend(fresh);
                        } else {
                            out.push(StartItem::Folder(StartFolder { id: folder.id.clone(), name: folder.name.clone(), apps: fresh }));
                        }
                    }
                }
            }
            normalize_start_items(&mut out);
            let after = count_items(&out);
            (out, ImportStats { apps: after.0.saturating_sub(before.0), folders: after.1.saturating_sub(before.1), duplicates })
        }
    }
}

fn fail_import(app: &mut App, context: &'static str, error: impl std::fmt::Display) {
    let msg = format!("{}: {error}", tr(context));
    app.st.start_import_status = Some(msg.clone());
    app.say(tr("Import from Windows Start menu"), &msg);
    app.dirty |= topic::VIEW;
}

impl App {
    /// Refresh the undo button and dismiss an old confirmation when Settings opens.
    pub(crate) fn prepare_start_import(&mut self) {
        self.st.start_import = None;
        self.st.start_import_undo = undo_path().is_file();
    }

    pub(crate) fn reset_start_import_prompt(&mut self) {
        self.st.start_import = None;
    }

    /// Read the Windows Start menu and ask whether to replace or merge.
    pub(crate) fn prompt_start_import(&mut self) {
        self.st.start_import_status = None;
        match build_plan(&self.st) {
            Ok(plan) => {
                self.st.start_import = Some(plan);
                self.dirty |= topic::VIEW;
            }
            Err(e) => {
                self.st.start_import = None;
                fail_import(self, "Could not read the Windows Start menu", e);
            }
        }
    }

    pub(crate) fn apply_start_import(&mut self, mode: StartImportMode) {
        let Some(plan) = self.st.start_import.clone() else { return };
        let existing = if mode == StartImportMode::Merge { start::items(&self.st) } else { Vec::new() };
        let (items, mut stats) = apply_import(&existing, &plan.items, mode);
        stats.duplicates += plan.duplicates;

        let backup = backup_path();
        if let Err(e) = self.st.cfg.save(&backup) {
            fail_import(self, "Could not back up the current configuration", e);
            return;
        }
        let previous = self.st.cfg.bar.start_pins.clone();
        let bytes = match serde_json::to_vec(&previous) {
            Ok(b) => b,
            Err(e) => {
                fail_import(self, "Could not back up the current configuration", e);
                return;
            }
        };
        if let Err(e) = smooth_core::store::write_atomic(&undo_path(), &bytes) {
            fail_import(self, "Could not back up the current configuration", e);
            return;
        }

        self.set(|c| c.bar.start_pins = Some(items));
        self.save();
        self.st.start_import = None;
        self.st.start_import_undo = undo_path().is_file();
        let full = import_summary(stats.apps, stats.folders, stats.duplicates, &plan.skipped);
        self.st.start_import_status = Some(full);
        self.say(tr("Import complete"), &import_brief(stats.apps, stats.folders, plan.skipped.len()));
        self.dirty |= topic::VIEW;
    }

    /// Restore the pinned items saved before the last import.
    pub(crate) fn undo_start_import(&mut self) {
        let path = undo_path();
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.st.start_import_undo = path.is_file();
                fail_import(self, "Could not undo the import", e);
                return;
            }
        };
        let previous: Option<Vec<StartItem>> = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => {
                self.st.start_import_undo = path.is_file();
                fail_import(self, "Could not undo the import", e);
                return;
            }
        };
        self.set(|c| c.bar.start_pins = previous);
        self.save();
        let _ = std::fs::remove_file(&path);
        self.st.start_import = None;
        self.st.start_import_undo = path.is_file();
        let msg = tr("Import undone").to_string();
        self.st.start_import_status = Some(msg.clone());
        self.say(&msg, "");
        self.dirty |= topic::VIEW;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use os::start_layout::{StartPinned, WindowsStartLayout};

    fn state(ids: &[&str]) -> State {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, polish: false, russian: false, accent: None };
        let mut st = State::new(Default::default(), look);
        st.apps = ids.iter().map(|id| os::apps::App { id: (*id).into(), name: (*id).into(), ..Default::default() }).collect();
        st
    }
    fn layout(items: Vec<StartPinned>, skipped: Vec<&str>) -> WindowsStartLayout {
        WindowsStartLayout { path: PathBuf::new(), items, skipped: skipped.into_iter().map(String::from).collect() }
    }
    fn folder(id: &str, name: &str, apps: &[&str]) -> StartItem {
        StartItem::Folder(StartFolder { id: id.into(), name: name.into(), apps: apps.iter().map(|s| s.to_string()).collect() })
    }

    #[test]
    fn plan_keeps_windows_order_folders_names_and_skips_unknown_and_duplicates() {
        let layout = layout(
            vec![
                StartPinned::App("P~Store.App!Main".into()),
                StartPinned::Folder { id: "guid-1".into(), name: "Работа".into(), apps: vec!["W~Work.One".into(), "W~Missing".into(), "W~Work.Two".into()] },
                StartPinned::App("W~Store.App!Main".into()),
                StartPinned::App("W~Unique".into()),
            ],
            vec!["nested"],
        );
        let plan = plan_with(&layout, |raw| {
            let id = windows_id(raw);
            ["Store.App!Main", "Work.One", "Work.Two", "Unique"].contains(&id).then(|| id.to_string())
        });
        assert_eq!(plan.items, vec![StartItem::App("Store.App!Main".into()), folder("guid-1", "Работа", &["Work.One", "Work.Two"]), StartItem::App("Unique".into()),]);
        assert_eq!((plan.apps, plan.folders, plan.duplicates), (4, 1, 1));
        assert_eq!(plan.skipped, vec!["nested", "W~Missing"]);
    }

    #[test]
    fn merge_appends_without_duplicates_and_joins_same_name_folders() {
        let existing = vec![StartItem::App("a".into()), folder("f1", "Music", &["b", "c"]), StartItem::App("d".into())];
        let imported = vec![StartItem::App("a".into()), StartItem::App("e".into()), folder("w1", "Music", &["c", "f"]), folder("w2", "Work", &["g", "h"])];
        let (out, stats) = apply_import(&existing, &imported, StartImportMode::Merge);
        assert_eq!(out, vec![StartItem::App("a".into()), folder("f1", "Music", &["b", "c", "f"]), StartItem::App("d".into()), StartItem::App("e".into()), folder("w2", "Work", &["g", "h"]),]);
        assert_eq!(stats, ImportStats { apps: 4, folders: 1, duplicates: 2 });
    }

    #[test]
    fn replace_uses_only_the_imported_items_in_order() {
        let existing = vec![StartItem::App("old".into())];
        let imported = vec![folder("w1", "A", &["one", "two"]), StartItem::App("three".into())];
        let (out, stats) = apply_import(&existing, &imported, StartImportMode::Replace);
        assert_eq!(out, imported);
        assert_eq!(stats, ImportStats { apps: 3, folders: 1, duplicates: 0 });
    }

    #[test]
    fn planned_items_are_normalized_so_single_app_folders_dissolve() {
        let layout = layout(vec![StartPinned::Folder { id: "w1".into(), name: "One".into(), apps: vec!["W~Only".into(), "W~Gone".into()] }, StartPinned::App("W~Next".into())], vec![]);
        let plan = plan_with(&layout, |raw| {
            let id = windows_id(raw);
            (id == "Only" || id == "Next").then(|| id.to_string())
        });
        assert_eq!(plan.items, vec![StartItem::App("Only".into()), StartItem::App("Next".into())]);
        assert_eq!(plan.skipped, vec!["W~Gone"]);
    }

    #[test]
    fn windows_prefixes_are_stripped_and_existing_matches_keep_their_spelling() {
        let st = state(&["MSEdge", "OpenAI.Codex_2p2nqsd0c76g0!App"]);
        assert_eq!(resolve_id(&st, "W~msedge"), Some("MSEdge".into()));
        assert_eq!(resolve_id(&st, "P~OpenAI.Codex_2p2nqsd0c76g0!App"), Some("OpenAI.Codex_2p2nqsd0c76g0!App".into()));
    }

    #[test]
    fn undo_snapshot_round_trips_null_and_folders() {
        let pins = Some(vec![StartItem::App("a".into()), folder("f1", "Работа", &["b", "c"])]);
        let bytes = serde_json::to_vec(&pins).unwrap();
        let back: Option<Vec<StartItem>> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, pins);
        let none: Option<Vec<StartItem>> = None;
        let bytes = serde_json::to_vec(&none).unwrap();
        let back: Option<Vec<StartItem>> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, None);
    }
}
