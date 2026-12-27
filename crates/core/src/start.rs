//! Windows Start Menu pins and folder groups.
use crate::tasks::{mend_id, Shortcut};
use serde::{Deserialize, Serialize};

/// An item in the Start Menu's pinned grid: either an app or a named folder of apps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StartPin {
    App(String),
    Folder(StartFolder),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartFolder {
    pub id: String,
    pub name: String,
    pub items: Vec<String>,
}

/// Whether `id` is pinned at root or inside any folder.
pub fn contains_app(pins: &[StartPin], id: &str) -> bool {
    pins.iter().any(|p| match p {
        StartPin::App(a) => a == id,
        StartPin::Folder(f) => f.items.iter().any(|a| a == id),
    })
}

/// Pin or unpin an app in Start. Unpinning drops folders that become empty.
pub fn toggle_app(pins: &mut Vec<StartPin>, id: String, on: bool) {
    remove_app(pins, &id);
    if on {
        pins.push(StartPin::App(id));
    }
}

/// Remove `id` from root and from any folder, pruning folders left empty.
pub fn remove_app(pins: &mut Vec<StartPin>, id: &str) {
    for p in pins.iter_mut() {
        if let StartPin::Folder(f) = p {
            f.items.retain(|a| a != id);
        }
    }
    pins.retain(|p| match p {
        StartPin::App(a) => a != id,
        StartPin::Folder(f) => !f.items.is_empty(),
    });
}

fn next_folder_id(pins: &[StartPin]) -> String {
    let used = |id: &str| pins.iter().any(|p| matches!(p, StartPin::Folder(f) if f.id == id));
    (1usize..).map(|n| format!("folder:{n}")).find(|id| !used(id)).unwrap()
}

/// Create a new folder, optionally moving `app` into it (in-place if `app` was at root).
pub fn add_folder(pins: &mut Vec<StartPin>, name: String, app: Option<String>) -> String {
    let id = next_folder_id(pins);
    let mut items = vec![];
    let mut at = None;
    if let Some(app_id) = app {
        at = pins.iter().position(|p| matches!(p, StartPin::App(a) if a == &app_id));
        remove_app(pins, &app_id);
        items.push(app_id);
    }
    let folder = StartPin::Folder(StartFolder { id: id.clone(), name, items });
    match at.filter(|&i| i <= pins.len()) {
        Some(i) => pins.insert(i, folder),
        None => pins.push(folder),
    }
    id
}

/// Move `app_id` into `folder_id`, or out to root when `folder_id` is `None`.
pub fn move_to_folder(pins: &mut Vec<StartPin>, app_id: &str, folder_id: Option<&str>) {
    remove_app(pins, app_id);
    if let Some(fid) = folder_id {
        if let Some(StartPin::Folder(f)) = pins.iter_mut().find(|p| matches!(p, StartPin::Folder(f) if f.id == fid)) {
            if !f.items.iter().any(|a| a == app_id) {
                f.items.push(app_id.to_string());
            }
            return;
        }
    }
    pins.push(StartPin::App(app_id.to_string()));
}

/// Toggle `app_id` inside `folder_id` without deleting `folder_id` if it becomes empty.
pub fn toggle_in_folder(pins: &mut Vec<StartPin>, folder_id: &str, app_id: &str) {
    let in_target = pins.iter().any(|p| matches!(p, StartPin::Folder(f) if f.id == folder_id && f.items.iter().any(|a| a == app_id)));
    if in_target {
        if let Some(StartPin::Folder(f)) = pins.iter_mut().find(|p| matches!(p, StartPin::Folder(f) if f.id == folder_id)) {
            f.items.retain(|a| a != app_id);
        }
        return;
    }
    for p in pins.iter_mut() {
        if let StartPin::Folder(f) = p {
            if f.id != folder_id {
                f.items.retain(|a| a != app_id);
            }
        }
    }
    pins.retain(|p| match p {
        StartPin::App(a) => a != app_id,
        StartPin::Folder(f) => f.id == folder_id || !f.items.is_empty(),
    });
    if let Some(StartPin::Folder(f)) = pins.iter_mut().find(|p| matches!(p, StartPin::Folder(f) if f.id == folder_id)) {
        f.items.push(app_id.to_string());
    }
}

/// Rename an existing folder.
pub fn rename_folder(pins: &mut [StartPin], folder_id: &str, name: String) {
    let name = name.trim().to_string();
    if name.is_empty() {
        return;
    }
    if let Some(StartPin::Folder(f)) = pins.iter_mut().find(|p| matches!(p, StartPin::Folder(f) if f.id == folder_id)) {
        f.name = name;
    }
}

/// Dissolve `folder_id` and place its apps back at root in its position.
pub fn ungroup_folder(pins: &mut Vec<StartPin>, folder_id: &str) {
    let Some(i) = pins.iter().position(|p| matches!(p, StartPin::Folder(f) if f.id == folder_id)) else {
        return;
    };
    if let StartPin::Folder(f) = pins.remove(i) {
        for (offset, id) in f.items.into_iter().enumerate() {
            pins.insert(i + offset, StartPin::App(id));
        }
    }
}

/// Remove `folder_id` and its pinned items.
pub fn delete_folder(pins: &mut Vec<StartPin>, folder_id: &str) {
    pins.retain(|p| !matches!(p, StartPin::Folder(f) if f.id == folder_id));
}

/// Reorder either the root Start pins or the items inside `folder`.
pub fn reorder(pins: &mut [StartPin], folder: Option<&str>, from: usize, to: usize) {
    let shift = |slice: &mut [StartPin]| {
        if from < to && to < slice.len() {
            slice[from..=to].rotate_left(1);
        } else if to < from && from < slice.len() {
            slice[to..=from].rotate_right(1);
        }
    };
    match folder {
        None => shift(pins),
        Some(fid) => {
            if let Some(StartPin::Folder(f)) = pins.iter_mut().find(|p| matches!(p, StartPin::Folder(f) if f.id == fid)) {
                if from != to && from < f.items.len() && to < f.items.len() {
                    crate::layout::move_item(&mut f.items, from, to);
                }
            }
        }
    }
}

/// Normalize Start pins (both root apps and folder contents) against known installed apps.
pub fn mend(pins: &[StartPin], shortcuts: &[Shortcut], apps: &[(&str, &str)]) -> Vec<StartPin> {
    let mut out = Vec::with_capacity(pins.len());
    let mut seen_root = std::collections::HashSet::new();
    for p in pins {
        match p {
            StartPin::App(id) => {
                let id = mend_id(id, shortcuts, apps);
                if seen_root.insert(id.clone()) {
                    out.push(StartPin::App(id));
                }
            }
            StartPin::Folder(f) => {
                let mut items = Vec::with_capacity(f.items.len());
                let mut seen_folder = std::collections::HashSet::new();
                for id in &f.items {
                    let id = mend_id(id, shortcuts, apps);
                    if seen_folder.insert(id.clone()) {
                        items.push(id);
                    }
                }
                if !items.is_empty() {
                    out.push(StartPin::Folder(StartFolder { id: f.id.clone(), name: f.name.clone(), items }));
                }
            }
        }
    }
    out
}

#[derive(Deserialize)]
struct WinStartLayout {
    #[serde(rename = "pinnedList", default)]
    pinned_list: Vec<WinPinEntry>,
}

#[derive(Deserialize)]
struct WinPinEntry {
    #[serde(default)]
    id: String,
    #[serde(rename = "pinType", default)]
    pin_type: Option<u32>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    items: Vec<WinPinEntry>,
}

fn strip_win_prefix(id: &str) -> String {
    id.strip_prefix("W~").or_else(|| id.strip_prefix("P~")).unwrap_or(id).trim().to_string()
}

/// Parse the decrypted UTF-8 JSON payload from Windows 11's `start2.bin`.
pub fn parse_windows_pins(json: &[u8]) -> Option<Vec<StartPin>> {
    let layout: WinStartLayout = serde_json::from_slice(json).ok()?;
    let mut out = Vec::with_capacity(layout.pinned_list.len());
    for entry in layout.pinned_list {
        if entry.pin_type == Some(2) || !entry.items.is_empty() {
            let items: Vec<String> = entry.items.into_iter().map(|it| strip_win_prefix(&it.id)).filter(|id| !id.is_empty()).collect();
            if items.is_empty() {
                continue;
            }
            let id = if entry.id.is_empty() { format!("folder:{}", out.len()) } else { entry.id };
            out.push(StartPin::Folder(StartFolder { id, name: entry.name, items }));
        } else {
            let id = strip_win_prefix(&entry.id);
            if !id.is_empty() {
                out.push(StartPin::App(id));
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_start2_json_with_folders_and_prefixes() {
        let json = br#"{
            "pinnedList": [
                { "id": "P~Microsoft.WindowsStore_8wekyb3d8bbwe!App", "pinnedBy": 4 },
                {
                    "id": "{1dcfaabe-860c-401b-b3e2-740c7d0169f2}",
                    "pinnedBy": 4,
                    "pinType": 2,
                    "name": "Office",
                    "items": [
                        { "id": "W~Microsoft.Office.WINWORD.EXE.15", "pinnedBy": 4 },
                        { "id": "W~C:\\Apps\\Tool.exe", "pinnedBy": 4 },
                        { "id": "", "pinnedBy": 4 }
                    ]
                },
                { "id": "{empty}", "pinType": 2, "name": "Empty", "items": [] },
                { "id": "W~Microsoft.VisualStudioCode", "pinnedBy": 4 }
            ],
            "lastMigratedRevision": 3
        }"#;
        let pins = parse_windows_pins(json).unwrap();
        assert_eq!(
            pins,
            vec![
                StartPin::App("Microsoft.WindowsStore_8wekyb3d8bbwe!App".into()),
                StartPin::Folder(StartFolder {
                    id: "{1dcfaabe-860c-401b-b3e2-740c7d0169f2}".into(),
                    name: "Office".into(),
                    items: vec!["Microsoft.Office.WINWORD.EXE.15".into(), r"C:\Apps\Tool.exe".into()],
                }),
                StartPin::App("Microsoft.VisualStudioCode".into()),
            ]
        );
    }

    #[test]
    fn toggle_and_remove_prune_empty_folders() {
        let mut pins = vec![StartPin::App("a".into()), StartPin::Folder(StartFolder { id: "f1".into(), name: "Tools".into(), items: vec!["b".into(), "c".into()] })];
        assert!(contains_app(&pins, "b"));
        assert!(!contains_app(&pins, "z"));

        toggle_app(&mut pins, "b".into(), false);
        assert!(!contains_app(&pins, "b"));
        assert_eq!(pins.len(), 2);

        toggle_app(&mut pins, "c".into(), false);
        assert_eq!(pins, vec![StartPin::App("a".into())]);

        toggle_app(&mut pins, "z".into(), true);
        assert_eq!(pins, vec![StartPin::App("a".into()), StartPin::App("z".into())]);
    }

    #[test]
    fn mend_normalizes_case_and_folder_items() {
        let apps = [("Microsoft.VisualStudioCode", r"C:\VSCode\Code.exe"), ("Spotify.App", r"C:\Users\A\Spotify.exe")];
        let pins = vec![
            StartPin::App("microsoft.visualstudiocode".into()),
            StartPin::Folder(StartFolder { id: "f1".into(), name: "Music".into(), items: vec![r"C:\Users\A\Spotify.exe".into(), r"C:\Users\A\Spotify.exe".into()] }),
        ];
        let mended = mend(&pins, &[], &apps);
        assert_eq!(mended, vec![StartPin::App("Microsoft.VisualStudioCode".into()), StartPin::Folder(StartFolder { id: "f1".into(), name: "Music".into(), items: vec!["Spotify.App".into()] }),]);
    }

    #[test]
    fn folder_crud_operations_preserve_order_and_pruning() {
        let mut pins = vec![StartPin::App("a".into()), StartPin::App("b".into())];
        let fid = add_folder(&mut pins, "Work".into(), Some("a".into()));
        assert_eq!(pins, vec![StartPin::Folder(StartFolder { id: fid.clone(), name: "Work".into(), items: vec!["a".into()] }), StartPin::App("b".into())]);

        move_to_folder(&mut pins, "b", Some(&fid));
        assert_eq!(pins, vec![StartPin::Folder(StartFolder { id: fid.clone(), name: "Work".into(), items: vec!["a".into(), "b".into()] })]);

        rename_folder(&mut pins, &fid, " Office ".into());
        assert_eq!(pins, vec![StartPin::Folder(StartFolder { id: fid.clone(), name: "Office".into(), items: vec!["a".into(), "b".into()] })]);

        toggle_in_folder(&mut pins, &fid, "a");
        assert_eq!(pins, vec![StartPin::Folder(StartFolder { id: fid.clone(), name: "Office".into(), items: vec!["b".into()] })]);

        ungroup_folder(&mut pins, &fid);
        assert_eq!(pins, vec![StartPin::App("b".into())]);

        let empty_id = add_folder(&mut pins, "Empty".into(), None);
        assert_eq!(pins.len(), 2);
        delete_folder(&mut pins, &empty_id);
        assert_eq!(pins, vec![StartPin::App("b".into())]);
    }

    #[test]
    fn reorder_moves_root_and_folder_items() {
        let mut pins = vec![StartPin::App("a".into()), StartPin::Folder(StartFolder { id: "f1".into(), name: "F".into(), items: vec!["x".into(), "y".into(), "z".into()] }), StartPin::App("b".into())];
        reorder(&mut pins, None, 0, 2);
        assert!(matches!(&pins[2], StartPin::App(s) if s == "a"));
        reorder(&mut pins, Some("f1"), 2, 0);
        assert!(matches!(&pins[0], StartPin::Folder(f) if f.items == ["z", "x", "y"]));
    }
}

/// Keep the old selection and the result together so undo cannot discard later edits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreviousPins {
    pub previous: Option<Vec<StartPin>>,
    pub synced: bool,
    pub imported: Vec<StartPin>,
}

/// Append new items in Windows order. Names are labels, not folder identities.
pub fn combine(mut local: Vec<StartPin>, incoming: &[StartPin]) -> Vec<StartPin> {
    use std::collections::HashSet;
    let mut ids = HashSet::new();
    let mut apps = HashSet::new();
    for pin in &local {
        match pin {
            StartPin::App(a) => {
                apps.insert(a.to_lowercase());
            }
            StartPin::Folder(f) => {
                ids.insert(f.id.clone());
                apps.extend(f.items.iter().map(|a| a.to_lowercase()));
            }
        }
    }
    let mut fresh = |a: &str| !a.trim().is_empty() && apps.insert(a.to_lowercase());
    for pin in incoming {
        match pin {
            StartPin::App(a) if fresh(a) => local.push(pin.clone()),
            StartPin::Folder(f) => {
                let mut folder = f.clone();
                folder.items.retain(|a| fresh(a));
                if folder.items.is_empty() {
                    continue;
                }
                if folder.id.is_empty() || !ids.insert(folder.id.clone()) {
                    let mut i = ids.len();
                    loop {
                        folder.id = format!("import-{i}");
                        if ids.insert(folder.id.clone()) {
                            break;
                        }
                        i += 1;
                    }
                }
                local.push(StartPin::Folder(folder));
            }
            _ => {}
        }
    }
    local
}

#[test]
fn import_preserves_local_groups_and_filters_repeated_apps() {
    let folder = |app: &str| StartPin::Folder(StartFolder { id: "same".into(), name: "Tools".into(), items: vec![app.into()] });
    let pins = combine(vec![folder("A")], &[StartPin::App("a".into()), folder("B"), folder("b")]);
    let [StartPin::Folder(first), StartPin::Folder(second)] = &pins[..] else { panic!() };
    assert_ne!(first.id, second.id);
    assert_eq!(first.items, ["A"]);
    assert_eq!(second.items, ["B"]);
}
