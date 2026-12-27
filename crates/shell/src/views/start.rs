//! Start and search are one panel: typing turns the first into the second.
use crate::state::*;
use crate::ui::*;
use smooth_core::i18n::tr;
use smooth_core::start::{StartFolder, StartPin};
use smooth_core::{rect, Rect};

const PAD: f32 = 18.0;
const COLS: usize = 6;
const TILE: f32 = 92.0;
pub const ROWS: usize = 7;
const ROW: f32 = 50.0;
/// The card next to the results: its picture, names and button, and a line for everything else that can be done.
const CARD: f32 = 198.0;
const LINE: f32 = 34.0;
const APP_ROW: f32 = 42.0;
const LETTER_HEAD: f32 = 28.0;

/// What is pinned in Start: Windows Start Menu pins (when synced), the user's choice, or else the taskbar's pins.
pub fn pinned(st: &State) -> Vec<StartPin> {
    if st.cfg.search.sync_windows_pins {
        if let Some(p) = &st.windows_start_pins {
            return p.clone();
        }
    }
    if let Some(p) = &st.cfg.bar.start_pins {
        return p.clone();
    }
    if let Some(p) = &st.windows_start_pins {
        return p.clone();
    }
    st.pins().iter().cloned().map(StartPin::App).collect()
}

pub fn is_pinned(st: &State, id: &str) -> bool {
    smooth_core::start::contains_app(&pinned(st), id)
}

pub fn containing_folder(st: &State, id: &str) -> Option<String> {
    pinned(st).into_iter().find_map(|p| match p {
        StartPin::Folder(f) if f.items.iter().any(|a| a == id) => Some(f.id),
        _ => None,
    })
}

fn open_folder(st: &State) -> Option<StartFolder> {
    let fid = st.start_folder.as_deref()?;
    pinned(st).into_iter().find_map(|p| match p {
        StartPin::Folder(f) if f.id == fid => Some(f),
        _ => None,
    })
}

fn picker_apps(st: &State, folder: &StartFolder) -> Vec<String> {
    let mut ids: Vec<String> = st.apps.iter().map(|a| a.id.clone()).collect();
    for id in &folder.items {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids
}

/// The apps listed below the pins.
fn listed(st: &State) -> &[smooth_platform::apps::App] {
    if st.cfg.search.all_apps {
        &st.apps
    } else {
        &[]
    }
}
fn app_letter(name: &str) -> char {
    name.trim_start().chars().next().map(|c| smooth_core::search::fold(c).to_ascii_uppercase()).filter(|c| c.is_ascii_alphabetic()).unwrap_or('#')
}
fn app_groups(apps: &[smooth_platform::apps::App]) -> Vec<(char, Vec<&smooth_platform::apps::App>)> {
    let mut map: std::collections::BTreeMap<char, Vec<&smooth_platform::apps::App>> = std::collections::BTreeMap::new();
    for a in apps {
        map.entry(app_letter(&a.name)).or_default().push(a);
    }
    map.into_iter().collect()
}
fn all_apps_height(groups: &[(char, Vec<&smooth_platform::apps::App>)]) -> f32 {
    if groups.is_empty() {
        0.0
    } else {
        34.0 + groups.iter().map(|(_, apps)| LETTER_HEAD + apps.len().div_ceil(2) as f32 * APP_ROW).sum::<f32>()
    }
}
pub fn letter_y(st: &State, target: char) -> f32 {
    let mut y = 30.0 + pinned(st).len().div_ceil(COLS).max(1) as f32 * TILE;
    let rec = recent(st);
    if rec > 0 {
        y += 34.0 + rec.div_ceil(2) as f32 * 48.0;
    }
    y += 34.0;
    for (ch, apps) in app_groups(listed(st)) {
        if ch == target {
            break;
        }
        y += LETTER_HEAD + apps.len().div_ceil(2) as f32 * APP_ROW;
    }
    y
}
fn searching(st: &State) -> bool {
    !st.draft(Field::Search).trim().is_empty()
}

pub fn size(st: &State, ctx: Ctx) -> (f32, f32) {
    if searching(st) {
        let list = (st.results.len().min(ROWS) as f32 * ROW).max(CARD + 3.0 * LINE);
        // Enough for any of them, so that it stays as it is while going through the list.
        let list = st.results.iter().take(ROWS).map(|h| CARD + h.more.len() as f32 * LINE).fold(list, f32::max);
        return (800.0f32.min(ctx.w - 24.0), PAD + 48.0 + 12.0 + list + 12.0 + 20.0 + PAD);
    }
    if let Some(f) = open_folder(st) {
        let count = if st.start_picking || f.items.is_empty() { picker_apps(st, &f).len() } else { f.items.len() };
        let rows = count.div_ceil(COLS).clamp(1, 4) as f32;
        return (640.0, (PAD + 48.0 + 12.0 + 46.0 + rows * TILE + 10.0 + 40.0 + PAD).min(ctx.h - 24.0));
    }
    if st.apps_index {
        let rows = 27usize.div_ceil(COLS) as f32;
        return (640.0, (PAD + 48.0 + 12.0 + 46.0 + rows * 56.0 + 10.0 + 40.0 + PAD).min(ctx.h - 24.0));
    }
    let pins = pinned(st).len().div_ceil(COLS).clamp(1, 4) as f32;
    let recent = if st.cfg.search.recent { st.recent.len().min(if st.recent_more { 8 } else { 4 }).div_ceil(2) as f32 } else { 0.0 };
    // Pins, 2 rows of recent files, and the first row of All apps faded at the bottom.
    let apps = if listed(st).is_empty() { 0.0 } else { 34.0 + LETTER_HEAD + APP_ROW };
    let list = 30.0 + pins * TILE + if recent > 0.0 { 34.0 + recent * 48.0 } else { 0.0 } + apps;
    (640.0, (PAD + 48.0 + 12.0 + list + 10.0 + 40.0 + PAD).min(ctx.h - 24.0))
}

pub fn draw(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area().inset(PAD, PAD);
    let top = a.cut_top(48.0);
    ui.field(top, Field::Search, tr("Search apps, files and the web"), Some(g::SEARCH), 15.0);
    a.cut_top(12.0);
    if searching(st) {
        return results(ui, a);
    }
    let mut foot = a.cut_bottom(40.0);
    a.cut_bottom(10.0);
    if let Some(f) = open_folder(st) {
        let mut head = a.cut_top(36.0);
        a.cut_top(10.0);
        ui.icon_button(head.cut_left(34.0).center(32.0, 32.0), g::BACK, tr("Back"), Act::StartFolder(None));
        head.cut_left(8.0);
        ui.icon_button(head.cut_right(34.0).center(32.0, 32.0), g::MORE, tr("more"), Act::Open(What::Menu(Menu::StartFolder(f.id.clone()))));
        head.cut_right(6.0);
        let add_label = tr("Add apps");
        let add_w = (ui.p.measure(add_label, 13.0, 600) + 40.0).min(180.0);
        let picking = st.start_picking || f.items.is_empty();
        ui.button(head.cut_right(add_w).center(add_w, 32.0), Some(if picking { g::CHECK } else { g::ADD }), add_label, if picking { Kind::Primary } else { Kind::Normal }, Act::StartFolderPick(None));
        head.cut_right(10.0);
        if st.field == Some(Field::FolderName) {
            ui.field(head.center(head.w, 34.0), Field::FolderName, tr("New folder"), None, 14.5);
        } else {
            let w = (ui.p.measure(&f.name, 15.0, 600) + 34.0).min(head.w);
            let mut title_r = head.cut_left(w);
            let s = ui.spot(title_r, &f.name, 10.0, Act::StartRenameFolder(f.id.clone()));
            s.tip = Some(tr("Rename").into());
            title_r.cut_left(6.0);
            ui.p.icon(g::EDIT, title_r.cut_right(22.0), 12.5, c.dim);
            ui.text(&f.name, title_r, 15.0, 600, c.text);
        }
        let count = if picking { picker_apps(st, &f).len() } else { f.items.len() };
        let list = count.div_ceil(COLS).max(1) as f32 * TILE;
        ui.out.body = Some((a, list));
    } else if st.apps_index {
        let mut head = a.cut_top(36.0);
        a.cut_top(10.0);
        ui.icon_button(head.cut_left(34.0).center(32.0, 32.0), g::BACK, tr("Back"), Act::StartAppsIndex(false));
        head.cut_left(8.0);
        ui.text(tr("All apps"), head, 15.0, 600, c.text);
        ui.out.body = Some((a, 27usize.div_ceil(COLS) as f32 * 56.0));
    } else {
        let groups = app_groups(listed(st));
        let list = 30.0 + pinned(st).len().div_ceil(COLS).max(1) as f32 * TILE + if recent(st) > 0 { 34.0 + recent(st).div_ceil(2) as f32 * 48.0 } else { 0.0 } + all_apps_height(&groups);
        ui.out.body = Some((a, list));
    }

    let me = foot.cut_left(260.0);
    let pic = rect(me.x, me.cy() - 15.0, 30.0, 30.0);
    ui.p.fill(pic, 15.0, c.accent);
    let name = if st.user.is_empty() { &st.cfg.general.name } else { &st.user };
    let initial: String = name.chars().next().unwrap_or('S').to_uppercase().collect();
    ui.center(&initial, pic, 13.5, 600, c.on_accent);
    ui.text(name, rect(pic.right() + 10.0, me.y, me.w - 40.0, me.h), 13.0, 600, c.text);
    ui.spot(me.inset(-4.0, 1.0), tr("Account settings"), 16.0, Act::Url("ms-settings:yourinfo".into()));
    for (gl, l, act) in [
        // Behind a menu, so that no single click turns the computer off.
        (g::POWER, tr("Power"), Act::Open(What::Menu(Menu::Power))),
        (g::LOCK, tr("Lock"), Act::Session(Session::Lock)),
        (g::SETTINGS, tr("Windows settings"), Act::Url("ms-settings:".into())),
    ] {
        let b = foot.cut_right(40.0);
        ui.icon_button(b.center(36.0, 36.0), gl, l, act).tip = Some(l.into());
    }
}
fn recent(st: &State) -> usize {
    if st.cfg.search.recent {
        st.recent.len().min(if st.recent_more { 12 } else { 4 })
    } else {
        0
    }
}

fn tile(ui: &mut Ui, r: Rect, id: &str, drag: Option<String>) {
    let name = ui.st.app_name(id);
    let q = r.inset(4.0, 3.0);
    if drag.as_ref().is_some_and(|k| ui.st.start_drag.as_deref() == Some(k.as_str())) {
        ui.p.fill(q, 16.0, ui.c.accent.alpha(0.18));
        ui.p.stroke(q, 16.0, 1.5, ui.c.accent.alpha(0.8));
    }
    let s = ui.spot(q, &name, 16.0, Act::Launch(id.into()));
    s.alt = Act::Open(What::Menu(Menu::StartApp(id.into())));
    s.drag = drag;
    let key = ui.st.cfg.bar.icons.get(id).map_or(id, |s| s.as_str());
    ui.picture(&IconRef::App(key.into()), rect(q.cx() - 20.0, q.y + 12.0, 40.0, 40.0));
    ui.center(&name, rect(q.x + 5.0, q.bottom() - 28.0, q.w - 10.0, 20.0), 12.0, 400, ui.c.text);
}

fn pick_tile(ui: &mut Ui, r: Rect, folder_id: &str, id: &str, picked: bool) {
    let name = ui.st.app_name(id);
    let q = r.inset(4.0, 3.0);
    if picked {
        ui.p.fill(q, 16.0, ui.c.accent.alpha(0.18));
        ui.p.stroke(q, 16.0, 1.5, ui.c.accent.alpha(0.75));
    }
    ui.spot(q, &name, 16.0, Act::StartToggleInFolder(folder_id.into(), id.into())).role = Role::Toggle(picked);
    let key = ui.st.cfg.bar.icons.get(id).map_or(id, |s| s.as_str());
    ui.picture(&IconRef::App(key.into()), rect(q.cx() - 20.0, q.y + 12.0, 40.0, 40.0));
    if picked {
        let badge = rect(q.right() - 22.0, q.y + 6.0, 16.0, 16.0);
        ui.p.circle(badge.cx(), badge.cy(), 8.0, ui.c.accent);
        ui.p.icon(g::CHECK, badge, 10.0, ui.c.on_accent);
    }
    ui.center(&name, rect(q.x + 5.0, q.bottom() - 28.0, q.w - 10.0, 20.0), 12.0, 400, ui.c.text);
}

fn folder_tile(ui: &mut Ui, r: Rect, f: &StartFolder) {
    let q = r.inset(4.0, 3.0);
    let drag = Some(format!("f:{}", f.id));
    let dropping = ui.st.start_drop_folder.as_deref() == Some(f.id.as_str());
    if dropping {
        ui.p.fill(q, 16.0, ui.c.accent.alpha(0.24));
        ui.p.stroke(q, 16.0, 2.0, ui.c.accent);
    } else if ui.st.start_drag.as_deref() == drag.as_deref() {
        ui.p.fill(q, 16.0, ui.c.accent.alpha(0.18));
        ui.p.stroke(q, 16.0, 1.5, ui.c.accent.alpha(0.8));
    }
    let s = ui.spot(q, &f.name, 16.0, Act::StartFolder(Some(f.id.clone())));
    s.alt = Act::Open(What::Menu(Menu::StartFolder(f.id.clone())));
    s.drag = drag;
    let box_r = rect(q.cx() - 22.0, q.y + 10.0, 44.0, 44.0);
    ui.p.fill(box_r, 11.0, if dropping { ui.c.accent.alpha(0.28) } else { ui.c.track });
    ui.p.stroke(box_r, 11.0, 1.0, if dropping { ui.c.accent } else { ui.c.line });
    let inner = box_r.inset(5.0, 5.0);
    let step = 19.0;
    for (i, id) in f.items.iter().take(4).enumerate() {
        let key = ui.st.cfg.bar.icons.get(id).map_or(id.as_str(), |s| s.as_str());
        let x = inner.x + (i % 2) as f32 * step;
        let y = inner.y + (i / 2) as f32 * step;
        ui.picture(&IconRef::App(key.into()), rect(x, y, 15.0, 15.0));
    }
    ui.center(&f.name, rect(q.x + 5.0, q.bottom() - 28.0, q.w - 10.0, 20.0), 12.0, 400, ui.c.text);
}

pub fn body(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area();
    if let Some(f) = open_folder(st) {
        if st.start_picking || f.items.is_empty() {
            let apps = picker_apps(st, &f);
            for row in apps.chunks(COLS) {
                for (id, r) in row.iter().zip(a.cut_top(TILE).columns(COLS, 0.0)) {
                    let picked = f.items.iter().any(|x| x == id);
                    pick_tile(ui, r, &f.id, id, picked);
                }
            }
            return;
        }
        for row in f.items.chunks(COLS) {
            for (id, r) in row.iter().zip(a.cut_top(TILE).columns(COLS, 0.0)) {
                tile(ui, r, id, Some(format!("i:{id}")));
            }
        }
        return;
    }
    if st.apps_index {
        let groups = app_groups(listed(st));
        let has = |ch: char| groups.iter().any(|(c, _)| *c == ch);
        let letters: Vec<char> = std::iter::once('#').chain('A'..='Z').collect();
        for row in letters.chunks(COLS) {
            for (ch, r) in row.iter().zip(a.cut_top(56.0).columns(COLS, 6.0)) {
                let q = r.inset(2.0, 4.0);
                let label = ch.to_string();
                if has(*ch) {
                    ui.p.fill(q, 12.0, c.card);
                    ui.spot(q, &label, 12.0, Act::StartJump(*ch));
                    ui.center(&label, q, 16.0, 600, c.text);
                } else {
                    ui.center(&label, q, 15.0, 400, c.faint);
                }
            }
        }
        return;
    }
    let mut head = a.cut_top(30.0);
    let add_label = tr("New folder");
    let add_w = ui.p.measure(add_label, 13.0, 600) + 40.0;
    ui.button(head.cut_right(add_w).center(add_w, 26.0), Some(g::ADD), add_label, Kind::Quiet, Act::StartNewFolder(None));
    ui.text(tr("Pinned"), head.inset(6.0, 0.0), 13.0, 600, c.dim);
    let pins = pinned(st);
    if pins.is_empty() {
        ui.text(tr("Right-click an app to pin it here"), a.cut_top(TILE).inset(6.0, 0.0), 13.0, 400, c.faint);
    }
    for row in pins.chunks(COLS) {
        for (pin, r) in row.iter().zip(a.cut_top(TILE).columns(COLS, 0.0)) {
            match pin {
                StartPin::App(id) => tile(ui, r, id, Some(format!("a:{id}"))),
                StartPin::Folder(f) => folder_tile(ui, r, f),
            }
        }
    }
    if recent(st) > 0 {
        let mut rhead = a.cut_top(34.0);
        if st.recent.len() > 4 {
            let label = tr("more");
            let w = ui.p.measure(label, 13.0, 600) + 40.0;
            ui.button(rhead.cut_right(w).center(w, 26.0), Some(if st.recent_more { g::UP } else { g::DOWN }), label, Kind::Quiet, Act::StartRecentMore);
        }
        ui.text(tr("Recent"), rhead.inset(6.0, 0.0), 13.0, 600, c.dim);
        for row in st.recent[..recent(st)].chunks(2) {
            for ((name, path), mut r) in row.iter().zip(a.cut_top(48.0).columns(2, 6.0)) {
                r = r.inset(2.0, 2.0);
                ui.spot(r, name, 12.0, Act::Url(path.clone())).alt = Act::Open(What::Menu(Menu::File(path.clone())));
                r.cut_left(8.0);
                ui.picture(&IconRef::File(path.clone()), r.cut_left(28.0).center(26.0, 26.0));
                r.cut_left(10.0);
                ui.text(name, r, 12.5, 400, c.text);
            }
        }
    }
    // Clean alphabetical A-Z grouped list for All apps.
    let groups = app_groups(listed(st));
    if !groups.is_empty() {
        let mut ahead = a.cut_top(34.0);
        let az = "A–Z";
        let w = ui.p.measure(az, 12.5, 600) + 22.0;
        ui.button(ahead.cut_right(w).center(w, 26.0), None, az, Kind::Quiet, Act::StartAppsIndex(true));
        ui.text(tr("All apps"), ahead.inset(6.0, 0.0), 13.0, 600, c.dim);
        for (ch, apps) in groups {
            let mut lrow = a.cut_top(LETTER_HEAD);
            let badge = lrow.cut_left(30.0).center(26.0, 22.0);
            ui.p.fill(badge, 6.0, c.well);
            let label = ch.to_string();
            ui.center(&label, badge, 12.0, 600, c.accent);
            ui.spot(badge, &label, 6.0, Act::StartAppsIndex(true));
            lrow.cut_left(8.0);
            ui.p.fill(rect(lrow.x, lrow.cy(), lrow.w - 6.0, 1.0), 0.0, c.line);
            for row in apps.chunks(2) {
                for (app, mut r) in row.iter().zip(a.cut_top(APP_ROW).columns(2, 6.0)) {
                    r = r.inset(2.0, 2.0);
                    ui.spot(r, &app.name, 11.0, Act::Launch(app.id.clone())).alt = Act::Open(What::Menu(Menu::StartApp(app.id.clone())));
                    r.cut_left(8.0);
                    let key = st.cfg.bar.icons.get(&app.id).map_or(app.id.as_str(), |s| s.as_str());
                    ui.picture(&IconRef::App(key.into()), r.cut_left(26.0).center(24.0, 24.0));
                    r.cut_left(10.0);
                    ui.text(&app.name, r, 13.0, 400, c.text);
                }
            }
        }
    }
}

fn results(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    let mut foot = a.cut_bottom(20.0);
    for (key, what) in [("Enter", tr("Open")), ("Ctrl + Enter", tr("As administrator")), ("↑ ↓", tr("Choose")), ("Esc", tr("Close"))] {
        let w = ui.p.measure(key, 11.0, 600) + 12.0;
        let k = foot.cut_left(w);
        ui.p.fill(k, 6.0, c.track);
        ui.center(key, k, 11.0, 600, c.dim);
        foot.cut_left(7.0);
        let w = ui.p.measure(what, 11.5, 400) + 18.0;
        ui.text(what, foot.cut_left(w), 11.5, 400, c.faint);
    }
    a.cut_bottom(12.0);
    let mut side = a.cut_right(a.w * 0.4);
    a.cut_right(14.0);
    if st.results.is_empty() {
        ui.empty(a, g::SEARCH, tr("Nothing found"), st.draft(Field::Search));
        return;
    }
    for (i, h) in st.results.iter().take(ROWS).enumerate() {
        let r = a.cut_top(ROW);
        let q = r.inset(0.0, 1.5);
        if i == st.selected {
            ui.out.ring = Some((q, 13.0));
        }
        let s = ui.spot(q, &format!("{}. {}", h.title, h.kind), 13.0, Act::Result(i));
        s.role = Role::Radio(i == st.selected);
        s.alt = match (&h.act, &h.icon) {
            (Act::Launch(id), _) => Act::Open(What::Menu(Menu::StartApp(id.clone()))),
            (_, IconRef::File(p)) => Act::Open(What::Menu(Menu::File(p.clone()))),
            _ => Act::None,
        };
        let mut r = q.inset(10.0, 0.0);
        ui.picture(&h.icon, r.cut_left(30.0).center(28.0, 28.0));
        r.cut_left(12.0);
        let w = ui.p.measure(h.kind, 11.5, 400) + 4.0;
        ui.right(h.kind, r.cut_right(w), 11.5, 400, c.faint);
        r.cut_right(8.0);
        if h.sub.is_empty() {
            ui.text(&h.title, r, 13.5, 600, c.text);
        } else {
            ui.text(&h.title, rect(r.x, r.y + 5.0, r.w, 20.0), 13.5, 600, c.text);
            ui.text(&h.sub, rect(r.x, r.y + 24.0, r.w, 17.0), 11.5, 400, c.dim);
        }
    }
    let Some(h) = st.results.get(st.selected) else { return };
    ui.card(side);
    side = side.inset(14.0, 16.0);
    let file = matches!(h.icon, IconRef::File(_));
    let pic = side.cut_top(if file { 76.0 } else { 62.0 });
    match &h.icon {
        IconRef::File(p) => ui.picture(&IconRef::File(format!("preview:{p}")), pic.center(110.0, 72.0)),
        i => ui.picture(i, pic.center(58.0, 58.0)),
    }
    side.cut_top(10.0);
    ui.center(&h.title, side.cut_top(24.0), 16.0, 600, c.text);
    ui.center(if h.sub.is_empty() { h.kind } else { &h.sub }, side.cut_top(20.0), 12.0, 400, c.dim);
    side.cut_top(12.0);
    ui.button(side.cut_top(36.0), None, tr("Open"), Kind::Primary, Act::Result(st.selected));
    for (gl, l, act) in &h.more {
        if side.h < LINE {
            break;
        }
        side.cut_top(2.0);
        let mut r = side.cut_top(32.0);
        let bad = *gl == g::DELETE;
        ui.spot(r, l, 10.0, act.clone());
        r.cut_left(10.0);
        ui.p.icon(*gl, r.cut_left(18.0), 14.0, if bad { c.bad } else { c.dim });
        r.cut_left(10.0);
        ui.text(l, r, 13.0, 400, if bad { c.bad } else { c.text });
    }
}
