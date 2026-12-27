//! Start and search are one panel: typing turns the first into the second.
//! Pinned apps and folders live in the same grid; dragging them reorders the
//! grid, makes folders or moves apps between folders.
use crate::state::*;
use crate::surface::Cx;
use crate::ui::*;
use smooth_compose::Layer;
use smooth_core::color::Color;
use smooth_core::config::{SearchCfg, StartFolder, StartHeight, StartItem};
use smooth_core::i18n::tr;
use smooth_core::{rect, Rect};
use std::time::Instant;

pub(crate) const PAD: f32 = 18.0;
pub(crate) const COLS: usize = 6;
pub(crate) const TILE: f32 = 92.0;
pub const ROWS: usize = 7;
const ROW: f32 = 50.0;
/// The card next to the results: its picture, names and button, and a line for everything else that can be done.
const CARD: f32 = 198.0;
const LINE: f32 = 34.0;
pub(crate) const HEAD: f32 = 30.0;
const PANEL_TOP: f32 = 8.0;
const PANEL_HEADER: f32 = 36.0;
const PANEL_BOTTOM: f32 = 8.0;
/// Everything outside the scrolled body: padding, the search row and the account footer.
const CHROME: f32 = PAD + 48.0 + 12.0 + 10.0 + 40.0 + PAD;
/// The menu never takes more than the screen less this. With the dock's margin this leaves 16 above it.
const SCREEN_GAP: f32 = 24.0;
/// How much of the apps below the pins is shown before they scroll.
const APPS_PEEK: f32 = 2.4 * TILE;
/// Width of the scrolled body in interface units.
pub const BODY_WIDTH: f32 = 640.0 - 2.0 * PAD;
/// How long an app has to rest on another top-level app before a folder is offered.
pub const FOLDER_HOVER_MS: u64 = 550;

pub(crate) const PANEL_KEY: &str = "@start-panel";
const SLOT_KEY: &str = "@start-slot";
const PANEL_SLOT_KEY: &str = "@start-folder-slot";
const TITLE_SIZE: f32 = 13.0;
const TITLE_WEIGHT: u16 = 400;
const TITLE_PAD: f32 = 10.0;
const TITLE_BOX_H: f32 = 30.0;
const TITLE_RADIUS: f32 = 14.0;
const RENAME_BUTTON: f32 = 26.0;
const RENAME_CONTROLS_W: f32 = 56.0;

/// What is in Start: the user's items, or else the taskbar's pins as plain apps.
pub fn items(st: &State) -> Vec<StartItem> {
    match &st.cfg.bar.start_pins {
        Some(items) => items.clone(),
        None => st.pins().iter().cloned().map(StartItem::App).collect(),
    }
}

/// Every pinned app, including those in folders, in visible order.
pub fn pinned(st: &State) -> Vec<String> {
    let mut out = vec![];
    for item in items(st) {
        match item {
            StartItem::App(id) => out.push(id),
            StartItem::Folder(folder) => out.extend(folder.apps),
        }
    }
    out
}

pub fn has_folder(st: &State, id: &str) -> bool {
    items(st).iter().any(|item| matches!(item, StartItem::Folder(folder) if folder.id == id))
}

pub fn folder(st: &State, id: &str) -> Option<StartFolder> {
    items(st).into_iter().find_map(|item| match item {
        StartItem::Folder(folder) if folder.id == id => Some(folder),
        _ => None,
    })
}

fn listed(st: &State) -> &[smooth_platform::apps::App] {
    if st.cfg.search.all_apps {
        &st.apps
    } else {
        &[]
    }
}
fn searching(st: &State) -> bool {
    !st.draft(Field::Search).trim().is_empty()
}
fn recent(st: &State) -> usize {
    if st.cfg.search.recent {
        st.recent.len().min(6)
    } else {
        0
    }
}

#[derive(Clone, Debug)]
pub(crate) enum TileKind {
    App(String),
    Folder(StartFolder),
    Slot,
}

#[derive(Clone, Debug)]
pub(crate) struct Tile {
    pub(crate) key: String,
    pub(crate) rect: Rect,
    pub(crate) kind: TileKind,
    /// Top-level item index, or app index in the open folder.
    pub(crate) index: usize,
    pub(crate) source: Option<StartSource>,
    pub(crate) shown: bool,
}

#[derive(Clone)]
pub(crate) struct PanelGeom {
    pub(crate) id: String,
    /// Index of the open folder among all top-level items.
    pub(crate) index: usize,
    pub(crate) rect: Rect,
    pub(crate) folder: StartFolder,
    pub(crate) tiles: Vec<Tile>,
}

pub(crate) struct Layout {
    top: Vec<Tile>,
    panel: Option<PanelGeom>,
    pins_height: f32,
    empty: bool,
}

enum Entry {
    Item(usize),
    Slot { shown: bool, key: &'static str },
}

fn panel_height(rows: usize) -> f32 {
    PANEL_TOP + PANEL_HEADER + rows.max(1) as f32 * TILE + PANEL_BOTTOM
}

fn build_layout(st: &State, width: f32, preview: bool) -> Layout {
    build_layout_for(st, width, preview, st.start_folder.as_deref())
}

fn build_layout_for(st: &State, width: f32, preview: bool, folder: Option<&str>) -> Layout {
    let all = items(st);
    let open_idx = folder.and_then(|id| all.iter().position(|item| matches!(item, StartItem::Folder(folder) if folder.id == id)));
    let drag = if preview { st.start_drag.as_ref() } else { None };

    let mut top_entries: Vec<Entry> = Vec::new();
    if let Some(drag) = drag {
        match &drag.source {
            StartSource::Top(from) => {
                for i in 0..all.len() {
                    if i != *from {
                        top_entries.push(Entry::Item(i));
                    }
                }
                if let StartTarget::TopGap(gap) = drag.target {
                    let at = gap.min(top_entries.len());
                    top_entries.insert(at, Entry::Slot { shown: true, key: SLOT_KEY });
                } else {
                    let at = (*from).min(top_entries.len());
                    top_entries.insert(at, Entry::Slot { shown: false, key: "" });
                }
            }
            StartSource::FolderApp { .. } => {
                for i in 0..all.len() {
                    top_entries.push(Entry::Item(i));
                }
                if let StartTarget::TopGap(gap) = drag.target {
                    let at = gap.min(top_entries.len());
                    top_entries.insert(at, Entry::Slot { shown: true, key: SLOT_KEY });
                }
            }
        }
    } else {
        top_entries.extend((0..all.len()).map(Entry::Item));
    }

    let panel_entries: Option<Vec<Entry>> = open_idx.map(|index| {
        let StartItem::Folder(folder) = &all[index] else { unreachable!() };
        let mut entries: Vec<Entry> = (0..folder.apps.len()).map(Entry::Item).collect();
        if let Some(drag) = drag {
            if let StartSource::FolderApp { folder: id, app } = &drag.source {
                if *id == folder.id {
                    if let Some(from) = folder.apps.iter().position(|a| a == app) {
                        entries.remove(from);
                        let (at, shown, key) = match drag.target {
                            StartTarget::FolderGap(gap) => (gap.min(entries.len()), true, PANEL_SLOT_KEY),
                            _ => (from.min(entries.len()), false, ""),
                        };
                        entries.insert(at, Entry::Slot { shown, key });
                    }
                }
            }
        }
        entries
    });

    let cw = width / COLS as f32;
    let mut y = HEAD;
    let mut col = 0usize;
    let mut top_tiles = Vec::new();
    let mut panel_out = None;
    let empty = top_entries.is_empty();
    for entry in top_entries {
        match entry {
            Entry::Item(i) if open_idx == Some(i) => {
                if col > 0 {
                    y += TILE;
                    col = 0;
                }
                let StartItem::Folder(folder) = &all[i] else { continue };
                let entries = panel_entries.as_ref().expect("open folder entries");
                let rows = entries.len().div_ceil(COLS);
                let prect = rect(0.0, y, width, panel_height(rows));
                let mut tiles = Vec::new();
                for (k, entry) in entries.iter().enumerate() {
                    let row = k / COLS;
                    let column = k % COLS;
                    let cell = rect(column as f32 * cw, y + PANEL_TOP + PANEL_HEADER + row as f32 * TILE, cw, TILE);
                    match entry {
                        Entry::Item(ai) => {
                            let app = folder.apps[*ai].clone();
                            tiles.push(Tile {
                                key: format!("app:{app}"),
                                rect: cell,
                                kind: TileKind::App(app.clone()),
                                index: *ai,
                                source: Some(StartSource::FolderApp { folder: folder.id.clone(), app }),
                                shown: true,
                            });
                        }
                        Entry::Slot { shown, key } => {
                            tiles.push(Tile { key: (*key).into(), rect: cell, kind: TileKind::Slot, index: 0, source: None, shown: *shown });
                        }
                    }
                }
                panel_out = Some(PanelGeom { id: folder.id.clone(), index: i, rect: prect, folder: folder.clone(), tiles });
                y += panel_height(rows);
                col = 0;
            }
            Entry::Item(i) => {
                if col == COLS {
                    y += TILE;
                    col = 0;
                }
                let cell = rect(col as f32 * cw, y, cw, TILE);
                let (kind, key, source) = match &all[i] {
                    StartItem::App(id) => (TileKind::App(id.clone()), format!("app:{id}"), StartSource::Top(i)),
                    StartItem::Folder(folder) => (TileKind::Folder(folder.clone()), format!("folder:{}", folder.id), StartSource::Top(i)),
                };
                top_tiles.push(Tile { key, rect: cell, kind, index: i, source: Some(source), shown: true });
                col += 1;
            }
            Entry::Slot { shown, key } => {
                if col == COLS {
                    y += TILE;
                    col = 0;
                }
                let cell = rect(col as f32 * cw, y, cw, TILE);
                top_tiles.push(Tile { key: (*key).into(), rect: cell, kind: TileKind::Slot, index: 0, source: None, shown });
                col += 1;
            }
        }
    }
    if col > 0 {
        y += TILE;
    }
    if top_tiles.is_empty() && panel_out.is_none() {
        y = HEAD + TILE;
    }
    Layout { top: top_tiles, panel: panel_out, pins_height: y, empty }
}

/// The pinned grid and folder panel of one folder state, in body coordinates.
pub(crate) struct FrameSnapshot {
    pub top: Vec<Tile>,
    pub panel: Option<PanelGeom>,
    pub pins_height: f32,
    pub tail_h: f32,
    pub empty: bool,
}

/// Snapshot of the pinned part for any folder state, not only the current one.
pub(crate) fn snapshot(st: &State, width: f32, folder: Option<&str>) -> FrameSnapshot {
    snapshot_with(st, width, folder, false)
}

/// Like `snapshot`, but while an app is being dragged the layout is the drag preview:
/// the app is already out of its folder card and the top grid shows the drop gap.
pub(crate) fn snapshot_for_motion(st: &State, width: f32, folder: Option<&str>) -> FrameSnapshot {
    snapshot_with(st, width, folder, st.start_drag.is_some())
}

fn snapshot_with(st: &State, width: f32, folder: Option<&str>, preview: bool) -> FrameSnapshot {
    let layout = build_layout_for(st, width, preview, folder);
    FrameSnapshot { top: layout.top, panel: layout.panel, pins_height: layout.pins_height, tail_h: tail_height(st), empty: layout.empty }
}

/// The original grid cell of a place a drag starts from, for the pointer grip.
pub fn source_rect(st: &State, width: f32, source: &StartSource) -> Option<Rect> {
    let layout = build_layout(st, width, false);
    match source {
        StartSource::Top(index) => layout.top.iter().find(|t| t.index == *index && t.source.is_some()).map(|t| t.rect),
        StartSource::FolderApp { folder, app } => layout.panel.as_ref().filter(|p| p.id == *folder)?.tiles.iter().find(|t| matches!(&t.kind, TileKind::App(id) if id == app)).map(|t| t.rect),
    }
}

/// Places that move while a drag previews its new order, keyed by the tile's stable identity.
pub fn anim_targets(st: &State) -> Vec<(String, Rect)> {
    let layout = build_layout(st, BODY_WIDTH, true);
    let mut out = Vec::new();
    for tile in &layout.top {
        if tile.shown && !tile.key.is_empty() {
            out.push((tile.key.clone(), tile.rect));
        }
    }
    if let Some(panel) = &layout.panel {
        out.push((PANEL_KEY.into(), panel.rect));
        for tile in &panel.tiles {
            if tile.shown && !tile.key.is_empty() {
                out.push((tile.key.clone(), tile.rect));
            }
        }
    }
    out
}

fn placed(st: &State, key: &str, target: Rect) -> Rect {
    match st.start_anim.get(key) {
        Some(anim) => anim.rect(Instant::now()),
        None => target,
    }
}

fn placed_alpha(st: &State, key: &str) -> f32 {
    match st.start_anim.get(key) {
        Some(anim) => anim.alpha_at(Instant::now()),
        None => 1.0,
    }
}

fn fade(c: Color, alpha: f32) -> Color {
    c.alpha((c.a * alpha.clamp(0.0, 1.0)).clamp(0.0, 1.0))
}

fn tile_key<'a>(st: &'a State, id: &'a str) -> &'a str {
    st.cfg.bar.icons.get(id).map_or(id, |s| s.as_str())
}

fn folder_label(folder: &StartFolder) -> String {
    if folder.name.trim().is_empty() {
        tr("Folder").to_string()
    } else {
        folder.name.clone()
    }
}

fn app_spot(ui: &mut Ui, q: Rect, id: &str, source: Option<StartSource>, alpha: f32) {
    if alpha <= 0.5 {
        return;
    }
    let name = ui.st.app_name(id);
    let s = ui.spot(q, &name, 16.0, Act::Launch(id.into()));
    s.alt = Act::Open(What::Menu(Menu::StartApp(id.into())));
    s.start = source;
}

fn draw_app_content(ui: &mut Ui, r: Rect, id: &str, alpha: f32) {
    let q = r.inset(4.0, 3.0);
    let key = tile_key(ui.st, id).to_string();
    ui.picture_alpha(&IconRef::App(key), rect(q.cx() - 20.0, q.y + 12.0, 40.0, 40.0), alpha);
    let name = ui.st.app_name(id);
    ui.center(&name, rect(q.x + 5.0, q.bottom() - 28.0, q.w - 10.0, 20.0), 12.0, 400, fade(ui.c.text, alpha));
}

/// Where the miniatures of a closed folder sit inside its `boxr` container.
/// The container stays as it is (54×50, corner radius 15); the previews are laid
/// out in a square, centred grid with at least 6 units of clear space on every
/// side, safely inside the rounded corners. Partial last rows are centred too,
/// so one, three, five etc. apps look balanced instead of sticking to one corner.
pub(crate) fn folder_thumb_rects(boxr: Rect, n: usize) -> Vec<Rect> {
    const PAD: f32 = 6.0;
    const GAP: f32 = 3.0;
    const MAX_SIDE: f32 = 20.0;
    let inner = boxr.inset(PAD, PAD);
    if n == 0 || inner.w <= 0.0 || inner.h <= 0.0 {
        return Vec::new();
    }
    let cols = ((n as f32).sqrt().ceil() as usize).max(1);
    let rows = n.div_ceil(cols);
    let side = ((inner.w - GAP * (cols - 1) as f32) / cols as f32).min((inner.h - GAP * (rows - 1) as f32) / rows as f32).min(MAX_SIDE).max(0.0);
    let block_h = rows as f32 * side + (rows - 1) as f32 * GAP;
    let top = inner.y + (inner.h - block_h) / 2.0;
    let mut out = Vec::with_capacity(n);
    for row in 0..rows {
        let count = cols.min(n - row * cols);
        let row_w = count as f32 * side + (count - 1) as f32 * GAP;
        let left = inner.x + (inner.w - row_w) / 2.0;
        let y = top + row as f32 * (side + GAP);
        for col in 0..count {
            out.push(rect(left + col as f32 * (side + GAP), y, side, side));
        }
    }
    out
}

/// The apps a folder tile's preview may show, without the one currently being
/// dragged out of that very folder (it is already on the pointer) — unless the
/// dragged app is brought back over its own folder before being dropped, when it
/// belongs in the preview again.
fn folder_preview_apps<'a>(st: &'a State, folder: &'a StartFolder) -> Vec<&'a str> {
    let dragged = st.start_drag.as_ref().and_then(|drag| match &drag.source {
        StartSource::FolderApp { folder: source, app } if *source == folder.id => {
            let back = matches!(&drag.target, StartTarget::IntoFolder(target) if *target == folder.id);
            (!back).then_some(app.as_str())
        }
        _ => None,
    });
    folder.apps.iter().filter(|id| Some(id.as_str()) != dragged).map(String::as_str).collect()
}

/// Whether a folder's own app is being dragged back over that same folder, still held.
pub(crate) fn drag_returns_to_folder(st: &State, folder_id: &str) -> bool {
    let Some(drag) = st.start_drag.as_ref() else { return false };
    matches!((&drag.source, &drag.target),
        (StartSource::FolderApp { folder, .. }, StartTarget::IntoFolder(target))
            if folder.as_str() == folder_id && target == folder_id)
}

/// The square container the miniatures of a folder tile live in, relative to the tile's own corner.
fn folder_thumb_box() -> Rect {
    let q = rect(0.0, 0.0, BODY_WIDTH / COLS as f32, TILE).inset(4.0, 3.0);
    rect(q.cx() - 27.0, q.y + 8.0, 54.0, 50.0)
}

fn folder_thumb_slots(apps: &[&str]) -> Vec<(String, Rect)> {
    let n = apps.len().min(9);
    let start = apps.len() - n;
    apps[start..].iter().copied().zip(folder_thumb_rects(folder_thumb_box(), n)).map(|(id, cell)| (id.to_string(), cell)).collect()
}

/// The app ids and tile-local thumbnail places a folder tile's preview shows right now.
pub(crate) fn folder_thumb_targets(st: &State, folder: &StartFolder) -> Vec<(String, Rect)> {
    folder_thumb_slots(&folder_preview_apps(st, folder))
}

/// The thumbnail places of a plain app list (a folder's contents at a moment in time).
pub(crate) fn folder_thumb_layout(apps: &[String]) -> Vec<(String, Rect)> {
    let ids: Vec<&str> = apps.iter().map(String::as_str).collect();
    folder_thumb_slots(&ids)
}

fn draw_folder_content(ui: &mut Ui, r: Rect, folder: &StartFolder, alpha: f32) {
    let st = ui.st;
    let q = r.inset(4.0, 3.0);
    let boxr = rect(q.cx() - 27.0, q.y + 8.0, 54.0, 50.0);
    ui.p.fill(boxr, 15.0, fade(ui.c.track, alpha));
    ui.p.stroke(boxr, 15.0, 1.0, fade(ui.c.line, alpha));
    let targets = folder_thumb_targets(st, folder);
    let now = Instant::now();
    let anims = st.folder_thumbs.get(&folder.id);
    for (id, cell) in &targets {
        let (local, a) = match anims.and_then(|m| m.get(id)) {
            Some(anim) => (anim.rect(now), anim.alpha_at(now)),
            None => (*cell, 1.0),
        };
        let a = a.clamp(0.0, 1.0);
        if a <= 0.001 {
            continue;
        }
        let cellr = rect(r.x + local.x, r.y + local.y, local.w, local.h);
        let key = tile_key(st, id).to_string();
        ui.picture_alpha(&IconRef::App(key), cellr, alpha * a);
    }
    if let Some(anims) = anims {
        for (id, anim) in anims {
            if targets.iter().any(|(shown, _)| shown == id) {
                continue;
            }
            let a = anim.alpha_at(now).clamp(0.0, 1.0);
            if a <= 0.001 {
                continue;
            }
            let local = anim.rect(now);
            let cellr = rect(r.x + local.x, r.y + local.y, local.w, local.h);
            let key = tile_key(st, id).to_string();
            ui.picture_alpha(&IconRef::App(key), cellr, alpha * a);
        }
    }
    let label = folder_label(folder);
    ui.center(&label, rect(q.x + 5.0, q.bottom() - 28.0, q.w - 10.0, 20.0), 12.0, 400, fade(ui.c.text, alpha));
}

fn highlight(ui: &Ui, r: Rect, alpha: f32) {
    let a = r.inset(2.0, 2.0);
    ui.p.fill(a, 18.0, fade(ui.c.track, alpha));
}

fn placeholder(ui: &Ui, r: Rect) {
    let a = r.inset(5.0, 5.0);
    ui.p.fill(a, 17.0, ui.c.track);
}

fn app_tile(ui: &mut Ui, r: Rect, id: &str, source: Option<StartSource>, lit: bool, alpha: f32) {
    if alpha <= 0.001 {
        return;
    }
    if lit {
        highlight(ui, r, alpha);
    }
    let q = r.inset(4.0, 3.0);
    app_spot(ui, q, id, source, alpha);
    draw_app_content(ui, r, id, alpha);
}

fn folder_tile(ui: &mut Ui, r: Rect, tile: &Tile, folder: &StartFolder, lit: bool, alpha: f32) {
    if alpha <= 0.001 {
        return;
    }
    if lit {
        highlight(ui, r, alpha);
    }
    if alpha > 0.5 {
        let q = r.inset(4.0, 3.0);
        let label = folder_label(folder);
        let s = ui.spot(q, &label, 16.0, Act::StartFolder(Some(folder.id.clone())));
        s.start = tile.source.clone();
    }
    draw_folder_content(ui, r, folder, alpha);
}

fn drag_kind(all: &[StartItem], source: &StartSource) -> Option<TileKind> {
    match source {
        StartSource::Top(index) => match all.get(*index) {
            Some(StartItem::App(id)) => Some(TileKind::App(id.clone())),
            Some(StartItem::Folder(folder)) => Some(TileKind::Folder(folder.clone())),
            None => None,
        },
        StartSource::FolderApp { app, .. } => Some(TileKind::App(app.clone())),
    }
}

fn draw_floating(ui: &mut Ui, kind: &TileKind, r: Rect) {
    let c = ui.c;
    // A restrained lift: two soft layers and the same tile content, sized as on the grid.
    ui.p.fill(rect(r.x + 4.0, r.y + 8.0, (r.w - 8.0).max(0.0), (r.h - 5.0).max(0.0)), 20.0, Color::BLACK.alpha(0.10));
    ui.p.fill(rect(r.x + 2.0, r.y + 5.0, (r.w - 4.0).max(0.0), (r.h - 3.0).max(0.0)), 18.0, Color::BLACK.alpha(0.12));
    let q = r.inset(4.0, 3.0);
    ui.p.fill(q, 16.0, c.card);
    ui.p.stroke(q, 16.0, 1.0, c.line);
    match kind {
        TileKind::App(id) => draw_app_content(ui, r, id, 1.0),
        TileKind::Folder(folder) => draw_folder_content(ui, r, folder, 1.0),
        TileKind::Slot => {}
    }
}

fn floating(ui: &mut Ui, all: &[StartItem], width: f32) {
    let Some(drag) = &ui.st.start_drag else { return };
    let Some(kind) = drag_kind(all, &drag.source) else { return };
    let cw = width / COLS as f32;
    let r = rect(drag.body.0 - drag.grab.0, drag.body.1 - drag.grab.1, cw, TILE);
    draw_floating(ui, &kind, r);
}

/// Paints only the dragged tile at the origin of its own small layer, so it can stay
/// above a compositor folder transition while the drag continues.
pub(crate) fn paint_drag_preview_layer(layer: &Layer, cx: &Cx) {
    let Some(drag) = &cx.st.start_drag else { return };
    let all = items(cx.st);
    let Some(kind) = drag_kind(&all, &drag.source) else { return };
    let cw = BODY_WIDTH / COLS as f32;
    let _ = layer.paint(cw, TILE + 4.0, cx.scale, |p| {
        let mut ui = Ui::new(p, cx.st, cx.ctx);
        draw_floating(&mut ui, &kind, rect(0.0, 0.0, cw, TILE));
    });
}

/// The back button, the name's rounded hover area and the text inside it. The name is
/// centred on the whole menu; its widest box leaves the back button and a small gap clear.
/// `reserve` keeps room on the right for the rename confirm/cancel controls, attached to
/// the field's right edge in the same pill.
fn header_boxes_with(panel: Rect, text_w: f32, reserve: f32) -> (Rect, Rect, Rect) {
    let header = rect(panel.x + 8.0, panel.y + PANEL_TOP, (panel.w - 16.0).max(0.0), PANEL_HEADER);
    let back = rect(header.x, header.cy() - 15.0, 30.0, 30.0);
    let side = 8.0 + 30.0 + 8.0;
    let max_w = (panel.w - 2.0 * side - reserve).max(0.0);
    let box_w = (text_w + 2.0 * TITLE_PAD).clamp(0.0, max_w);
    let pill = rect(panel.x + panel.w / 2.0 - box_w / 2.0, header.cy() - TITLE_BOX_H / 2.0, box_w, TITLE_BOX_H);
    let text = rect(pill.x + TITLE_PAD, panel.y + PANEL_TOP, (pill.w - 2.0 * TITLE_PAD).max(0.0), PANEL_HEADER);
    (back, pill, text)
}

fn header_boxes(panel: Rect, text_w: f32) -> (Rect, Rect, Rect) {
    header_boxes_with(panel, text_w, 0.0)
}

/// While the folder name is being edited, leave room to the right of the field for the
/// confirm and cancel buttons that share its pill.
fn header_edit_boxes(panel: Rect, text_w: f32) -> (Rect, Rect, Rect) {
    header_boxes_with(panel, text_w, RENAME_CONTROLS_W)
}

/// The card behind an open folder: its faint fill and frame.
fn draw_panel_card(ui: &mut Ui, resting: Rect, folder_id: &str) {
    let (st, c) = (ui.st, ui.c);
    ui.p.fill(resting, 19.0, c.card);
    if let Some(StartTarget::IntoFolder(id)) = st.start_drag.as_ref().map(|d| &d.target) {
        if *id == folder_id {
            ui.p.fill(resting, 19.0, c.track);
        }
    }
    ui.p.stroke(resting, 19.0, 1.0, c.line);
}

/// One folder panel's header and app grid at `resting`, without its card. `tiles` uses
/// the grid's per-tile glide while dragging apps inside the folder; otherwise the apps
/// are laid out here. `fixed` paints at the tiles' own rects, for a clipped layer that
/// has its own coordinate origin. The title is a stock place: hovering it shows the
/// shell's hover frame and renaming rings it, like every other field.
fn draw_panel_content(ui: &mut Ui, resting: Rect, folder: &StartFolder, editing: bool, tiles: Option<&PanelGeom>, fixed: bool) {
    let (st, c) = (ui.st, ui.c);
    let now = Instant::now();
    let anim = st.folder_edit_anim.value(now).clamp(0.0, 1.0);
    // After the field loses focus (apply, cancel, a click elsewhere) the controls keep
    // riding back into the pill until the animation settles at zero.
    let retracting = !editing && st.folder_edit_anim.target() < 0.5 && anim > 0.001;
    let controls = editing || retracting;
    let label = if editing { st.drafts.get(&Field::FolderName).map(|t| t.text.clone()).unwrap_or_default() } else { folder_label(folder) };
    let shown = if editing && label.is_empty() { tr("Folder name") } else { label.as_str() };
    let text_w = ui.p.measure(shown, TITLE_SIZE, TITLE_WEIGHT);
    let (back, base_box, base_text) = if controls { header_edit_boxes(resting, text_w) } else { header_boxes(resting, text_w) };
    let rename_p = if controls { anim } else { 0.0 };
    // The whole plate — field plus the confirm/cancel segment — stays centred under the
    // menu; as the buttons appear the field slides left by half their width.
    let group = if controls {
        rect(resting.x + resting.w / 2.0 - (base_box.w + RENAME_CONTROLS_W * rename_p) / 2.0, base_box.y, base_box.w + RENAME_CONTROLS_W * rename_p, base_box.h)
    } else {
        base_box
    };
    let boxr = if controls { rect(group.x, base_box.y, base_box.w, base_box.h) } else { base_box };
    let text = if controls { rect(boxr.x + TITLE_PAD, base_text.y, (boxr.w - 2.0 * TITLE_PAD).max(0.0), base_text.h) } else { base_text };

    ui.p.icon(g::BACK, back, 15.0, c.dim);
    let s = ui.spot(back, tr("Back"), 15.0, Act::StartFolder(None));
    s.label = tr("Back").into();

    // The name is a plain centred heading; hovering it shows the page's stock rounded
    // hover pill and the title spot carries the keyboard focus frame. While the name is
    // being edited the pill fades in under it and grows to the right into the attached
    // confirm/cancel segment; on leaving, both fade and slide back into the field.
    if controls && rename_p > 0.001 {
        ui.p.fill(group, TITLE_RADIUS, fade(c.track, rename_p));
    }
    if editing {
        // Keep the same left edge as the centred heading. The few spare pixels on the
        // right stop the edit box from scrolling by its 4px margin while the caret is at the end.
        let edit_rect = rect(text.x, text.y, text.w + 4.0, text.h);
        ui.edit(edit_rect, Field::FolderName, tr("Folder name"), TITLE_SIZE);
    } else {
        ui.center(&label, text, TITLE_SIZE, TITLE_WEIGHT, c.text);
        // Make the caret position available at once when the title is clicked.
        ui.out.edits.push((Field::FolderName, text, TITLE_SIZE));
    }
    let s = ui.spot(boxr, tr("Rename folder"), TITLE_RADIUS, Act::Field(Field::FolderName));
    s.label = tr("Rename folder").into();
    s.role = Role::Field;

    if controls && rename_p > 0.001 {
        // Check and cross sit inside the same pill, right against the input form, with no
        // separating wall. They slide out of its right edge and travel back into it.
        let boundary = boxr.right();
        let cy = boxr.cy();
        let check_slot = rect(boundary + 1.0, cy - RENAME_BUTTON / 2.0, RENAME_BUTTON, RENAME_BUTTON);
        let cross_slot = rect(boundary + 1.0 + RENAME_CONTROLS_W / 2.0, cy - RENAME_BUTTON / 2.0, RENAME_BUTTON, RENAME_BUTTON);
        let reveal = |p: f32, delay: f32, span: f32| ((p - delay) / span).clamp(0.0, 1.0);
        let check_p = reveal(rename_p, 0.05, 0.80);
        let cross_p = reveal(rename_p, 0.18, 0.75);
        let ext = rect(boundary, boxr.y, RENAME_CONTROLS_W * rename_p, boxr.h);
        if ext.w > 0.25 {
            ui.p.clip(ext);
            let travel = 0.55 + 0.45 * rename_p;
            if check_p > 0.001 {
                let sc = 0.60 + 0.40 * check_p;
                let sz = RENAME_BUTTON * sc;
                let cx = boundary + 14.0 * travel;
                ui.p.icon(g::CHECK, rect(cx - sz / 2.0, cy - sz / 2.0, sz, sz), 14.0 * sc, fade(c.accent, check_p));
            }
            if cross_p > 0.001 {
                let sc = 0.60 + 0.40 * cross_p;
                let sz = RENAME_BUTTON * sc;
                let cx = boundary + 42.0 * travel;
                ui.p.icon(g::CLOSE, rect(cx - sz / 2.0, cy - sz / 2.0, sz, sz), 12.5 * sc, fade(c.dim, cross_p));
            }
            ui.p.unclip();
        }
        if editing {
            if rename_p >= 0.5 {
                let s = ui.spot(check_slot, tr("Apply name"), 13.0, Act::ApplyFolderName);
                s.label = tr("Apply name").into();
            }
            if rename_p >= 0.9 {
                let s = ui.spot(cross_slot, tr("Cancel rename"), 13.0, Act::CancelFolderName);
                s.label = tr("Cancel rename").into();
            }
        }
    }

    if let Some(tiles) = tiles {
        for tile in &tiles.tiles {
            if !tile.shown {
                continue;
            }
            let (r, a) = if fixed {
                (tile.rect, 1.0)
            } else {
                (placed(st, &tile.key, tile.rect), placed_alpha(st, &tile.key).clamp(0.0, 1.0))
            };
            match &tile.kind {
                TileKind::App(id) => app_tile(ui, r, id, tile.source.clone(), false, a),
                TileKind::Slot => placeholder(ui, r),
                TileKind::Folder(_) => {}
            }
        }
    }
}

/// The open folder's card and its contents, when there is one.
fn draw_panel_layer(ui: &mut Ui, layout: &Layout, editing: bool) {
    let Some(panel) = &layout.panel else { return };
    ui.out.panel = Some(panel.rect);
    draw_panel_card(ui, panel.rect, &panel.folder.id);
    draw_panel_content(ui, panel.rect, &panel.folder, editing, Some(panel), false);
}

/// Paints the card's inner content (title, back button, app grid) into its own layer at
/// the panel's local origin, for the compositor transition.
pub(crate) fn paint_panel_content_layer(layer: &Layer, cx: &Cx, folder: &StartFolder, panel: &PanelGeom) {
    let (w, h) = (panel.rect.w, panel.rect.h);
    let local = rect(0.0, 0.0, w, h);
    let shifted = PanelGeom {
        id: panel.id.clone(),
        index: panel.index,
        rect: local,
        folder: folder.clone(),
        tiles: panel.tiles.iter().map(|t| { let mut t = t.clone(); t.rect = rect(t.rect.x - panel.rect.x, t.rect.y - panel.rect.y, t.rect.w, t.rect.h); t }).collect(),
    };
    let _ = layer.paint(w, h, cx.scale, |p| {
        let mut ui = Ui::new(p, cx.st, cx.ctx);
        draw_panel_content(&mut ui, local, folder, false, Some(&shifted), true);
    });
}
fn recent_height(st: &State) -> f32 {

    if recent(st) > 0 {
        34.0 + recent(st).div_ceil(2) as f32 * 48.0
    } else {
        0.0
    }
}

fn apps_height(st: &State) -> f32 {
    if listed(st).is_empty() {
        0.0
    } else {
        34.0 + listed(st).len().div_ceil(COLS) as f32 * TILE
    }
}

fn tail_height(st: &State) -> f32 {
    recent_height(st) + apps_height(st)
}

fn apps_peek(st: &State) -> f32 {
    // The beginning of all apps, or all of them when they are shorter than that:
    // never more room than there is something to put in it.
    apps_height(st).min(34.0 + APPS_PEEK)
}

/// Fit the pinned part into `room`. When whole rows do not fit, stop at the last
/// one that does, so a scrolled viewport never shows a sliced-off row.
fn fit_pinned(wanted: f32, folder_extra: f32, room: f32) -> f32 {
    if wanted <= room {
        return wanted;
    }
    let rows = ((room - HEAD - folder_extra) / TILE).floor();
    if rows >= 1.0 {
        HEAD + folder_extra + rows * TILE
    } else {
        room.max(0.0)
    }
}

/// The height of the pinned viewport for this layout. Automatic mode fits the whole
/// grid. Fixed mode keeps the chosen number of rows and grows only by the part of an
/// open folder that does not fit in the unused space of those rows, so a folder that
/// fits inside the menu leaves the outer menu still.
fn pinned_height(st: &State, layout: &Layout, room: f32) -> f32 {
    let folder_extra = layout.panel.as_ref().map_or(0.0, |p| (p.rect.h - TILE).max(0.0));
    let wanted = match st.cfg.search.start_height {
        StartHeight::Auto => layout.pins_height,
        StartHeight::Fixed => {
            let rows = st.cfg.search.start_rows.clamp(SearchCfg::START_ROWS_MIN, SearchCfg::START_ROWS_MAX) as f32;
            let base = HEAD + rows * TILE;
            if layout.panel.is_some() {
                base + (layout.pins_height - base).clamp(0.0, folder_extra)
            } else {
                base
            }
        }
    };
    fit_pinned(wanted, folder_extra, room)
}

/// The resting size of Start for the current settings and open folder, without animation.
pub(crate) fn static_size(st: &State, ctx: Ctx) -> (f32, f32) {
    if searching(st) {
        let list = (st.results.len().min(ROWS) as f32 * ROW).max(CARD + 3.0 * LINE);
        // Enough for any of them, so that it stays as it is while going through the list.
        let list = st.results.iter().take(ROWS).map(|h| CARD + h.more.len() as f32 * LINE).fold(list, f32::max);
        return (800.0f32.min(ctx.w - 24.0), PAD + 48.0 + 12.0 + list + 12.0 + 20.0 + PAD);
    }
    let layout = build_layout(st, BODY_WIDTH, false);
    let extras = recent_height(st) + apps_peek(st);
    let max = (ctx.h - SCREEN_GAP).max(0.0);
    let full_room = (max - CHROME).max(0.0);
    match st.cfg.search.start_height {
        StartHeight::Auto => {
            // Recent and All apps peek below the pins and take room from the growing grid.
            let room = (full_room - extras).max(0.0);
            let pins = pinned_height(st, &layout, room);
            (640.0, (CHROME + pins + extras).min(max))
        }
        StartHeight::Fixed => {
            // The chosen number of rows is the menu height. Recent and All apps live
            // below the pins inside the scrolled body: the reserved rows are never
            // reduced by them, and enabling them does not change the size of the menu.
            let pins = pinned_height(st, &layout, full_room);
            (640.0, (CHROME + pins).min(max))
        }
    }
}

pub fn size(st: &State, ctx: Ctx) -> (f32, f32) {
    static_size(st, ctx)
}

fn body_total(st: &State, width: f32) -> f32 {
    let layout = build_layout(st, width, true);
    layout.pins_height + tail_height(st)
}

/// Height of the top chrome above the body: padding, the search row and its gap.
pub(crate) const BODY_TOP: f32 = PAD + 48.0 + 12.0;
/// Height of the bottom chrome below the body: its gap and the account footer.
pub(crate) const BODY_BOTTOM: f32 = 10.0 + 40.0 + PAD;
/// Height of the footer band from its top to the bottom of the page.
pub(crate) const FOOT_H: f32 = 40.0 + PAD;
fn draw_search(ui: &mut Ui, top: Rect) {
    ui.field(top, Field::Search, tr("Search apps, files and the web"), Some(g::SEARCH), 15.0);
}

fn draw_footer(ui: &mut Ui, mut foot: Rect) {
    let (st, c) = (ui.st, ui.c);
    let me = foot.cut_left(260.0);
    let pic = rect(me.x, me.cy() - 15.0, 30.0, 30.0);
    let name = if st.user.is_empty() { &st.cfg.general.name } else { &st.user };
    if let Some(avatar) = st.icon(crate::icons::USER) {
        ui.p.image(&avatar, pic, 15.0, 1.0);
        ui.p.stroke(pic, 15.0, 1.0, fade(c.line, 0.75));
    } else {
        ui.p.fill(pic, 15.0, c.accent);
        let initial: String = name.chars().next().unwrap_or('S').to_uppercase().collect();
        ui.center(&initial, pic, 13.5, 600, c.on_accent);
    }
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

pub fn draw(ui: &mut Ui) {
    let st = ui.st;
    let mut a = ui.p.area().inset(PAD, PAD);
    let top = a.cut_top(48.0);
    draw_search(ui, top);
    a.cut_top(12.0);
    if searching(st) {
        return results(ui, a);
    }
    let foot = a.cut_bottom(40.0);
    a.cut_bottom(10.0);
    let total = body_total(st, a.w);
    ui.out.body = Some((a, total));
    draw_footer(ui, foot);
}

/// Paints the search row into its own layer at the top of the page, for a transition.
pub(crate) fn paint_search_layer(layer: &Layer, cx: &Cx, width: f32) {
    let _ = layer.paint(width, BODY_TOP, cx.scale, |p| {
        let mut ui = Ui::new(p, cx.st, cx.ctx);
        draw_search(&mut ui, rect(PAD, PAD, (width - 2.0 * PAD).max(0.0), 48.0));
    });
}

/// Paints the account footer into a layer whose top sits `FOOT_H` above the page bottom.
pub(crate) fn paint_footer_layer(layer: &Layer, cx: &Cx, width: f32) {
    let _ = layer.paint(width, FOOT_H, cx.scale, |p| {
        let mut ui = Ui::new(p, cx.st, cx.ctx);
        draw_footer(&mut ui, rect(PAD, 0.0, (width - 2.0 * PAD).max(0.0), 40.0));
    });
}

fn draw_pinned_heading(ui: &mut Ui, width: f32, empty: bool) {
    let c = ui.c;
    ui.text(tr("Pinned"), rect(0.0, 0.0, width, HEAD).inset(6.0, 0.0), 13.0, 600, c.dim);
    if empty {
        ui.text(tr("Right-click an app to pin it here"), rect(0.0, HEAD, width, TILE).inset(6.0, 0.0), 13.0, 400, c.faint);
    }
}

pub(crate) fn paint_heading_layer(layer: &Layer, cx: &Cx, width: f32, empty: bool) {
    let h = if empty { HEAD + TILE } else { HEAD };
    let _ = layer.paint(width, h, cx.scale, |p| {
        let mut ui = Ui::new(p, cx.st, cx.ctx);
        draw_pinned_heading(&mut ui, width, empty);
    });
}

fn draw_tail(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    if recent(st) > 0 {
        ui.text(tr("Recent"), a.cut_top(34.0).inset(6.0, 0.0), 13.0, 600, c.dim);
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
    // The list takes a moment after the start.
    if !listed(st).is_empty() {
        ui.text(tr("All apps"), a.cut_top(34.0).inset(6.0, 0.0), 13.0, 600, c.dim);
    }
    for row in listed(st).chunks(COLS) {
        for (app, r) in row.iter().zip(a.cut_top(TILE).columns(COLS, 0.0)) {
            app_tile(ui, r, &app.id, None, false, 1.0);
        }
    }
}

/// Paints only the slice `[region_top, region_top + region_height]` of the tail into a layer
/// of that height, keeping the content coordinates of the whole tail.
pub(crate) fn paint_tail_region_layer(layer: &Layer, cx: &Cx, width: f32, tail_h: f32, region_top: f32, region_height: f32) {
    let top = region_top.clamp(0.0, tail_h.max(0.0));
    let height = region_height.min((tail_h - top).max(0.0));
    if height <= 0.01 {
        return;
    }
    let _ = layer.paint(width, height, cx.scale, |p| {
        p.inner(rect(0.0, -top, width, height), |p| {
            let mut ui = Ui::new(p, cx.st, cx.ctx);
            draw_tail(&mut ui, rect(0.0, 0.0, width, tail_h));
        });
    });
}

fn paint_tile(ui: &mut Ui, tile: &Tile, r: Rect, target: Option<&StartTarget>, alpha: f32) {
    if !tile.shown || alpha <= 0.001 {
        return;
    }
    match &tile.kind {
        TileKind::App(id) => {
            let lit = matches!(target, Some(StartTarget::Merge(target_id)) if target_id == id);
            app_tile(ui, r, id, tile.source.clone(), lit, alpha);
        }
        TileKind::Folder(folder) => {
            let lit = matches!(target, Some(StartTarget::IntoFolder(id)) if *id == folder.id);
            folder_tile(ui, r, tile, folder, lit, alpha);
        }
        TileKind::Slot => placeholder(ui, r),
    }
}

fn draw_top_tile(ui: &mut Ui, tile: &Tile, target: Option<&StartTarget>, alpha: f32) {
    if !tile.shown || alpha <= 0.001 {
        return;
    }
    let st = ui.st;
    let r = placed(st, &tile.key, tile.rect);
    paint_tile(ui, tile, r, target, alpha);
}

/// Paints one top-level tile into its own layer at the origin, at full brightness.
/// The transition dims it with the layer's opacity.
pub(crate) fn paint_tile_layer(layer: &Layer, cx: &Cx, tile: &Tile, w: f32) {
    let mut t = tile.clone();
    t.rect = rect(0.0, 0.0, w, TILE);
    let _ = layer.paint(w, TILE, cx.scale, |p| {
        let mut ui = Ui::new(p, cx.st, cx.ctx);
        paint_tile(&mut ui, &t, rect(0.0, 0.0, w, TILE), None, 1.0);
    });
}

/// How strongly other pinned tiles recede while a folder is open.
pub(crate) const OTHER_TILES_DIM: f32 = 0.30;
/// Blur radius of the other pinned tiles, in interface units.
pub(crate) const OTHER_TILES_BLUR: f32 = 2.5;

/// Paints the top-level tiles and the tail sections that fall into the layer slice
/// `[origin, origin + height]` at full brightness. While a folder is open the layer is
/// shown through a single blur effect at `OTHER_TILES_DIM`.
pub(crate) fn paint_inactive_tiles(layer: &Layer, cx: &Cx, top: &[Tile], pins_height: f32, tail_h: f32, origin: f32, height: f32) {
    let width = BODY_WIDTH;
    let height = height.max(1.0);
    let _ = layer.paint(width, height, cx.scale, |p| {
        p.inner(rect(0.0, -origin, width, height), |p| {
            let mut ui = Ui::new(p, cx.st, cx.ctx);
            for tile in top {
                if !tile.shown || tile.key.is_empty() {
                    continue;
                }
                let r = placed(cx.st, &tile.key, tile.rect);
                let a = placed_alpha(cx.st, &tile.key).clamp(0.0, 1.0);
                paint_tile(&mut ui, tile, r, None, a);
            }
            if tail_h > 0.01 {
                draw_tail(&mut ui, rect(0.0, pins_height, width, tail_h));
            }
        });
    });
}

pub fn body(ui: &mut Ui) {
    let st = ui.st;
    let area = ui.p.area();
    let width = area.w;
    let layout = build_layout(st, width, true);
    let target = st.start_drag.as_ref().map(|d| &d.target);
    let all = items(st);
    // Other pinned tiles and the sections below them fade to 70% and blur softly while a
    // folder is open; only the panel and the chrome keep their full brightness and stay
    // sharp. They live in one shared layer behind the strips and take no input spots:
    // while a folder is open, the page's guard closes the folder on a click outside its card.
    let open = st.start_folder.is_some();

    draw_pinned_heading(ui, width, layout.empty);
    if !open {
        for tile in &layout.top {
            let alpha = placed_alpha(st, &tile.key).clamp(0.0, 1.0);
            draw_top_tile(ui, tile, target, alpha);
        }
    }
    draw_panel_layer(ui, &layout, st.field == Some(Field::FolderName));

    let tail_y = layout.pins_height;
    if !open {
        draw_tail(ui, rect(area.x, area.y + tail_y, area.w, (area.h - tail_y).max(0.0)));
    }
    floating(ui, &all, width);
}
// Drop placement.

pub(crate) struct DropHit {
    pub target: StartTarget,
    pub merge: Option<String>,
}

impl DropHit {
    fn none() -> Self {
        Self { target: StartTarget::None, merge: None }
    }
}

fn top_gap(index: usize, before: bool, from: Option<usize>) -> usize {
    match from {
        Some(from) => {
            if index == from {
                from
            } else {
                let rest = if index < from { index } else { index - 1 };
                if before {
                    rest
                } else {
                    rest + 1
                }
            }
        }
        None => {
            if before {
                index
            } else {
                index + 1
            }
        }
    }
}

fn nearest<'a>(tiles: impl Iterator<Item = &'a Tile> + Clone, x: f32, y: f32) -> Option<&'a Tile> {
    if let Some(hit) = tiles.clone().find(|t| t.rect.contains(x, y)) {
        return Some(hit);
    }
    tiles.min_by(|a, b| {
        let da = (a.rect.cx() - x).powi(2) + (a.rect.cy() - y).powi(2);
        let db = (b.rect.cx() - x).powi(2) + (b.rect.cy() - y).powi(2);
        da.total_cmp(&db)
    })
}

/// Where a Start drag would land at a point of the body's content coordinates.
pub fn drop_hit(st: &State, width: f32, x: f32, y: f32) -> DropHit {
    let Some(drag) = st.start_drag.as_ref() else { return DropHit::none() };
    let all = items(st);
    let from_top = match &drag.source {
        StartSource::Top(index) => Some(*index),
        StartSource::FolderApp { .. } => None,
    };
    let dragging_folder = from_top.is_some_and(|index| matches!(all.get(index), Some(StartItem::Folder(_))));
    let layout = build_layout(st, width, false);

    if let Some(panel) = &layout.panel {
        if panel.rect.contains(x, y) {
            match &drag.source {
                StartSource::FolderApp { folder, app } if *folder == panel.id => {
                    let StartItem::Folder(open) = &all[panel.index] else { return DropHit::none() };
                    let Some(from) = open.apps.iter().position(|a| a == app) else { return DropHit::none() };
                    let Some(tile) = nearest(panel.tiles.iter().filter(|t| matches!(t.kind, TileKind::App(_))), x, y) else {
                        return DropHit { target: StartTarget::FolderGap(0), merge: None };
                    };
                    let gap = top_gap(tile.index, x < tile.rect.cx(), Some(from));
                    return DropHit { target: StartTarget::FolderGap(gap), merge: None };
                }
                StartSource::Top(_) if !dragging_folder => {
                    return DropHit { target: StartTarget::IntoFolder(panel.id.clone()), merge: None };
                }
                StartSource::Top(from) => {
                    let gap = top_gap(panel.index, x < panel.rect.cx(), Some(*from));
                    return DropHit { target: StartTarget::TopGap(gap), merge: None };
                }
                _ => return DropHit::none(),
            }
        }
    }

    let top_tiles: Vec<&Tile> = layout.top.iter().filter(|t| t.shown).collect();
    if let Some(tile) = top_tiles.iter().copied().find(|t| t.rect.contains(x, y)) {
        let before = x < tile.rect.cx();
        match &tile.kind {
            TileKind::Folder(folder) => {
                if dragging_folder {
                    return DropHit { target: StartTarget::TopGap(top_gap(tile.index, before, from_top)), merge: None };
                }
                return DropHit { target: StartTarget::IntoFolder(folder.id.clone()), merge: None };
            }
            TileKind::App(target_id) => {
                if dragging_folder {
                    return DropHit { target: StartTarget::TopGap(top_gap(tile.index, before, from_top)), merge: None };
                }
                if from_top == Some(tile.index) {
                    return DropHit { target: StartTarget::TopGap(top_gap(tile.index, before, from_top)), merge: None };
                }
                let base = StartTarget::TopGap(top_gap(tile.index, before, from_top));
                return DropHit { target: base, merge: Some(target_id.clone()) };
            }
            TileKind::Slot => {}
        }
    }

    // Below the last grid row there is one more row's worth of room to drop at the end:
    // this also lets an app leave a folder when the open folder is the only pinned item.
    if y >= HEAD && y < layout.pins_height + TILE && x >= 0.0 && x <= width {
        if y >= layout.pins_height {
            let gap = match from_top {
                Some(_) => all.len().saturating_sub(1),
                None => all.len(),
            };
            return DropHit { target: StartTarget::TopGap(gap), merge: None };
        }
        let gap = match nearest(layout.top.iter().filter(|t| t.shown), x, y) {
            Some(tile) => top_gap(tile.index, x < tile.rect.cx(), from_top),
            None => match from_top {
                Some(from) => from.min(all.len().saturating_sub(1)),
                None => all.len(),
            },
        };
        return DropHit { target: StartTarget::TopGap(gap), merge: None };
    }
    DropHit::none()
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

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_core::config::Config;
    use smooth_platform::util::SystemLook;

    fn ctx(w: f32, h: f32) -> Ctx {
        Ctx { apps: 0, monitor: 1, w, h }
    }

    fn state(items: Vec<StartItem>) -> State {
        let look = SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None };
        let mut cfg = Config::default();
        cfg.search.recent = false;
        cfg.search.all_apps = false;
        cfg.bar.start_pins = Some(items);
        State::new(cfg, look)
    }

    fn apps(n: usize) -> Vec<StartItem> {
        (0..n).map(|i| StartItem::App(format!("app{i}"))).collect()
    }

    fn folder(id: &str, n: usize) -> StartItem {
        StartItem::Folder(StartFolder { id: id.into(), name: String::new(), apps: (0..n).map(|i| format!("inside{i}")).collect() })
    }

    fn menu_height(rows: usize) -> f32 {
        CHROME + HEAD + rows as f32 * TILE
    }

    #[test]
    fn automatic_height_follows_the_pinned_grid_row_by_row() {
        // An empty grid keeps the heading and one row for the hint.
        assert_eq!(size(&state(vec![]), ctx(1920.0, 2000.0)), (640.0, menu_height(1)));
        // Six top-level items fill one row, the seventh starts a new one.
        assert_eq!(size(&state(apps(6)), ctx(1920.0, 2000.0)).1, menu_height(1));
        assert_eq!(size(&state(apps(7)), ctx(1920.0, 2000.0)).1, menu_height(2));
        assert_eq!(size(&state(apps(12)), ctx(1920.0, 2000.0)).1, menu_height(2));
        assert_eq!(size(&state(apps(13)), ctx(1920.0, 2000.0)).1, menu_height(3));

        // A folder is one cell whatever the number of apps inside it.
        let mut items = vec![folder("f1", 8)];
        items.extend(apps(5));
        let rows = items.len().div_ceil(COLS);
        assert_eq!(rows, 1);
        assert_eq!(size(&state(items.clone()), ctx(1920.0, 2000.0)).1, menu_height(1));
        items.push(StartItem::App("extra".into()));
        assert_eq!(size(&state(items), ctx(1920.0, 2000.0)).1, menu_height(2));

        // Removing rows takes the height back.
        assert_eq!(size(&state(apps(19)), ctx(1920.0, 2000.0)).1, menu_height(4));
        assert_eq!(size(&state(apps(7)), ctx(1920.0, 2000.0)).1, menu_height(2));
        assert_eq!(size(&state(apps(0)), ctx(1920.0, 2000.0)).1, menu_height(1));
    }

    #[test]
    fn automatic_height_follows_folders_being_made_and_dissolved() {
        // Merging two of seven cells into a folder leaves six cells: the second row goes away.
        let mut items = apps(7);
        items.truncate(5);
        items.push(folder("f1", 2));
        assert_eq!(items.len(), 6);
        assert_eq!(size(&state(items.clone()), ctx(1920.0, 2000.0)).1, menu_height(1));

        // Dissolving that folder back into two apps brings the second row back.
        items.pop();
        items.extend([StartItem::App("extra1".into()), StartItem::App("extra2".into())]);
        assert_eq!(items.len(), 7);
        assert_eq!(size(&state(items), ctx(1920.0, 2000.0)).1, menu_height(2));
    }

    #[test]
    fn automatic_height_only_scrolls_when_the_screen_runs_out() {
        let fits = state(apps(30));
        let (_, h) = size(&fits, ctx(1920.0, 1080.0));
        assert_eq!(h, menu_height(5));
        assert_eq!(h - CHROME, body_total(&fits, BODY_WIDTH), "no scroll while every row fits");

        // 9 whole rows fit on 1080; a 10th cannot, so the menu stops at 9 clean rows and scrolls.
        let nine = state(apps(54));
        let (_, h) = size(&nine, ctx(1920.0, 1080.0));
        assert_eq!(h, menu_height(9));
        assert_eq!(h - CHROME, body_total(&nine, BODY_WIDTH));
        assert!(h < 1080.0 - SCREEN_GAP, "nine rows still have room above them");

        let ten = state(apps(60));
        let (_, h) = size(&ten, ctx(1920.0, 1080.0));
        assert_eq!(h, menu_height(9), "the last whole row bounds the viewport, with no sliced row");
        assert!(body_total(&ten, BODY_WIDTH) > h - CHROME, "the remaining row is scrolled");
        assert_eq!((body_total(&ten, BODY_WIDTH) - (h - CHROME)) % TILE, 0.0, "the scroll is whole rows long");

        // A taller screen takes all 10 rows without a scrollbar, and stops 24 short of it.
        let (_, h) = size(&ten, ctx(1920.0, 1440.0));
        assert_eq!(h, menu_height(10));
        assert_eq!(h - CHROME, body_total(&ten, BODY_WIDTH));
    }

    #[test]
    fn all_apps_take_no_more_room_than_they_fill() {
        let mut st = state(apps(7));
        st.cfg.search.all_apps = true;
        st.apps = (0..8).map(|i| smooth_platform::apps::App { id: format!("listed{i}"), name: format!("Listed {i}"), ..Default::default() }).collect();
        // Eight apps are two full rows, and that is exactly what the menu adds.
        let (_, h) = size(&st, ctx(1920.0, 2000.0));
        assert_eq!(h, menu_height(2) + 34.0 + 2.0 * TILE);
        assert_eq!(h - CHROME, body_total(&st, BODY_WIDTH));

        // A third row is only hinted at, and the rest scrolls.
        st.apps = (0..13).map(|i| smooth_platform::apps::App { id: format!("listed{i}"), name: format!("Listed {i}"), ..Default::default() }).collect();
        let (_, h) = size(&st, ctx(1920.0, 2000.0));
        assert_eq!(h, menu_height(2) + 34.0 + APPS_PEEK);
        assert!(body_total(&st, BODY_WIDTH) > h - CHROME);
    }

    #[test]
    fn fixed_height_keeps_its_rows_and_scrolls_only_past_them() {
        let mut one = state(apps(1));
        one.cfg.search.start_height = StartHeight::Fixed;
        one.cfg.search.start_rows = 3;
        let (_, h) = size(&one, ctx(1920.0, 2000.0));
        assert_eq!(h, menu_height(3));
        assert!(body_total(&one, BODY_WIDTH) < h - CHROME, "fewer items leave the height fixed, without a scroll");

        let mut few = state(apps(6));
        few.cfg.search.start_height = StartHeight::Fixed;
        few.cfg.search.start_rows = 3;
        assert_eq!(size(&few, ctx(1920.0, 2000.0)).1, menu_height(3));

        let mut exact = state(apps(18));
        exact.cfg.search.start_height = StartHeight::Fixed;
        exact.cfg.search.start_rows = 3;
        assert_eq!(size(&exact, ctx(1920.0, 2000.0)).1, menu_height(3));
        assert_eq!(body_total(&exact, BODY_WIDTH), menu_height(3) - CHROME);

        let mut more = state(apps(19));
        more.cfg.search.start_height = StartHeight::Fixed;
        more.cfg.search.start_rows = 3;
        let (_, h) = size(&more, ctx(1920.0, 2000.0));
        assert_eq!(h, menu_height(3));
        assert!(body_total(&more, BODY_WIDTH) > h - CHROME, "one row too many scrolls");

        // The range runs from 1 to 10 rows, and 10 rows still obey the screen:
        // on a shorter screen the viewport takes the whole rows that fit and scrolls.
        let mut small = state(apps(1));
        small.cfg.search.start_height = StartHeight::Fixed;
        small.cfg.search.start_rows = 1;
        assert_eq!(size(&small, ctx(1920.0, 2000.0)).1, menu_height(1));
        small.cfg.search.start_rows = 10;
        assert_eq!(size(&small, ctx(1920.0, 2000.0)).1, menu_height(10));
        assert_eq!(size(&small, ctx(1920.0, 1080.0)).1, menu_height(9));
        assert_eq!(size(&small, ctx(1920.0, 1440.0)).1, menu_height(10));

        // Invalid row counts cannot escape the range.
        small.cfg.search.start_rows = 0;
        assert_eq!(size(&small, ctx(1920.0, 2000.0)).1, menu_height(1));
        small.cfg.search.start_rows = 99;
        assert_eq!(size(&small, ctx(1920.0, 2000.0)).1, menu_height(10));
    }

    #[test]
    fn fixed_rows_are_not_stolen_by_recent_and_all_apps() {
        let mut items = vec![folder("f1", 8)];
        items.extend(apps(25));
        assert_eq!(items.len().div_ceil(COLS), 5);
        let mut st = state(items);
        st.cfg.search.recent = true;
        st.recent = (0..6).map(|i| (format!("file{i}.txt"), format!("C:\\file{i}.txt"))).collect();
        st.cfg.search.all_apps = true;
        st.apps = (0..61).map(|i| smooth_platform::apps::App { id: format!("listed{i}"), name: format!("Listed {i}"), ..Default::default() }).collect();
        st.cfg.search.start_height = StartHeight::Fixed;
        st.cfg.search.start_rows = 6;
        assert!(recent_height(&st) + apps_peek(&st) > 0.0);

        // Six fixed rows are six rows: Recent and All apps neither shorten the menu
        // nor reduce the pinned viewport, and they start right below the pinned grid.
        let (_, h) = size(&st, ctx(1920.0, 2000.0));
        assert_eq!(h, menu_height(6));
        assert_eq!(size(&st, ctx(1920.0, 1080.0)).1, menu_height(6));
        let layout = build_layout(&st, BODY_WIDTH, false);
        assert_eq!(layout.pins_height, HEAD + 5.0 * TILE);
        assert_eq!(body_total(&st, BODY_WIDTH), layout.pins_height + tail_height(&st));
        assert!(body_total(&st, BODY_WIDTH) > h - CHROME, "Recent and All apps scroll below the fixed rows");

        // Turning both sections off leaves the fixed menu at the same height.
        st.cfg.search.recent = false;
        st.cfg.search.all_apps = false;
        assert_eq!(size(&st, ctx(1920.0, 2000.0)).1, menu_height(6));
        assert_eq!(size(&st, ctx(1920.0, 1080.0)).1, menu_height(6));

        // Ten chosen rows on 1080 still clamp to nine whole rows, not fewer because
        // of the tail; the tail does not take space from the fixed pinned area.
        st.cfg.search.recent = true;
        st.cfg.search.all_apps = true;
        st.cfg.search.start_rows = 10;
        assert_eq!(size(&st, ctx(1920.0, 1080.0)).1, menu_height(9));
        st.cfg.search.recent = false;
        st.cfg.search.all_apps = false;
        assert_eq!(size(&st, ctx(1920.0, 1080.0)).1, menu_height(9));

        // With fewer pinned rows than the chosen number, the reserved empty rows are
        // usable: Recent begins right after the last pinned row inside the same height.
        let mut under = state(apps(2));
        under.cfg.search.recent = true;
        under.recent = (0..4).map(|i| (format!("f{i}.txt"), format!("C:\\f{i}.txt"))).collect();
        under.cfg.search.all_apps = true;
        under.apps = (0..8).map(|i| smooth_platform::apps::App { id: format!("a{i}"), name: format!("A{i}"), ..Default::default() }).collect();
        under.cfg.search.start_height = StartHeight::Fixed;
        under.cfg.search.start_rows = 3;
        assert_eq!(size(&under, ctx(1920.0, 2000.0)).1, menu_height(3));
        let layout = build_layout(&under, BODY_WIDTH, false);
        assert_eq!(layout.pins_height, HEAD + TILE);
        assert_eq!(body_total(&under, BODY_WIDTH), layout.pins_height + tail_height(&under));
        assert_eq!(tail_height(&under), 34.0 + 2.0 * 48.0 + 34.0 + 2.0 * TILE);

        // An open folder that fits inside the fixed rows also leaves the menu still
        // when Recent and All apps are enabled.
        let mut inside = vec![folder("f1", 8)];
        inside.extend(apps(9));
        let mut open = state(inside);
        open.cfg.search.recent = true;
        open.recent = (0..4).map(|i| (format!("f{i}.txt"), format!("C:\\f{i}.txt"))).collect();
        open.cfg.search.all_apps = true;
        open.apps = (0..8).map(|i| smooth_platform::apps::App { id: format!("a{i}"), name: format!("A{i}"), ..Default::default() }).collect();
        open.cfg.search.start_height = StartHeight::Fixed;
        open.cfg.search.start_rows = 5;
        open.start_folder = Some("f1".into());
        let (_, h) = size(&open, ctx(1920.0, 2000.0));
        assert_eq!(h, menu_height(5));
        let layout = build_layout(&open, BODY_WIDTH, false);
        assert!(layout.pins_height < menu_height(5) - CHROME, "the open folder fits in the fixed rows");
        assert_eq!(body_total(&open, BODY_WIDTH), layout.pins_height + tail_height(&open));
    }

    #[test]
    fn an_open_folder_is_counted_and_shown_whole() {
        // Automatic: the open folder's panel takes its own rows, and nothing is cut off.
        let mut st = state(vec![folder("f1", 8)]);
        st.start_folder = Some("f1".into());
        let panel = panel_height(2);
        let top = HEAD + panel;
        let (_, h) = size(&st, ctx(1920.0, 2000.0));
        assert_eq!(h, CHROME + top);
        assert_eq!(body_total(&st, BODY_WIDTH), top);

        // Fixed one row: a closed folder is one row; open, the menu grows only by the
        // panel's extra height, so the whole folder is visible without scrolling.
        st.start_folder = None;
        st.cfg.search.start_height = StartHeight::Fixed;
        st.cfg.search.start_rows = 1;
        let closed = size(&st, ctx(1920.0, 2000.0)).1;
        assert_eq!(closed, menu_height(1));
        st.start_folder = Some("f1".into());
        let (_, h) = size(&st, ctx(1920.0, 2000.0));
        assert_eq!(h, closed + panel - TILE);
        assert_eq!(h - CHROME, HEAD + panel);
        assert_eq!(h - CHROME, body_total(&st, BODY_WIDTH), "the folder panel itself is not clipped");

        // With top-level rows past the fixed limit, those rows still scroll.
        let mut st = state(vec![folder("f1", 8), StartItem::App("a".into()), StartItem::App("b".into())]);
        st.cfg.search.start_height = StartHeight::Fixed;
        st.cfg.search.start_rows = 1;
        st.start_folder = Some("f1".into());
        let (_, h) = size(&st, ctx(1920.0, 2000.0));
        assert_eq!(h, closed + panel - TILE);
        assert!(body_total(&st, BODY_WIDTH) > h - CHROME);
    }

    #[test]
    fn fixed_height_stays_still_when_the_folder_fits_inside_its_rows() {
        // Ten items fill two of five fixed rows, so there is room for the open folder.
        let mut items = vec![folder("f1", 8)];
        items.extend(apps(9));
        let mut st = state(items);
        st.cfg.search.start_height = StartHeight::Fixed;
        st.cfg.search.start_rows = 5;
        let closed = size(&st, ctx(1920.0, 2000.0)).1;
        assert_eq!(closed, menu_height(5));
        let before = snapshot(&st, BODY_WIDTH, None);
        st.start_folder = Some("f1".into());
        let after = snapshot(&st, BODY_WIDTH, Some("f1"));
        assert!(after.panel.is_some());
        assert!(after.pins_height > before.pins_height, "the grid makes room for the card");
        assert!(after.pins_height < menu_height(5) - CHROME, "the open folder fits in the fixed rows");
        assert_eq!(size(&st, ctx(1920.0, 2000.0)).1, closed, "the outer menu stays still");

        // On a shorter screen the same folder still only takes the rows that fit.
        let short = size(&st, ctx(1920.0, 600.0)).1;
        assert!(short <= 600.0 - SCREEN_GAP);
    }

    #[test]
    fn closed_folder_thumbnails_keep_clear_of_the_rounded_frame() {
        let boxr = rect(10.0, 20.0, 54.0, 50.0);
        let inside = |x: f32, y: f32| {
            let r = 15.0f32;
            let (cx, cy) = (x.clamp(boxr.x + r, boxr.right() - r), y.clamp(boxr.y + r, boxr.bottom() - r));
            (x - cx).powi(2) + (y - cy).powi(2) <= r * r + 1e-3
        };
        for n in 1..=9 {
            let rs = folder_thumb_rects(boxr, n);
            assert_eq!(rs.len(), n, "one thumbnail per app (up to nine)");
            for q in &rs {
                assert!((q.w - q.h).abs() < 1e-4 && q.w > 5.0, "square, readable preview");
                assert!(q.x >= boxr.x + 6.0 - 1e-3 && q.right() <= boxr.right() - 6.0 + 1e-3);
                assert!(q.y >= boxr.y + 6.0 - 1e-3 && q.bottom() <= boxr.bottom() - 6.0 + 1e-3);
                for (x, y) in [(q.x, q.y), (q.right(), q.y), (q.x, q.bottom()), (q.right(), q.bottom())] {
                    assert!(inside(x, y), "corner ({x},{y}) stays inside the rounded frame for {n} apps");
                }
            }
            for (i, a) in rs.iter().enumerate() {
                for b in rs.iter().skip(i + 1) {
                    let apart = a.right() + 1e-3 <= b.x || b.right() + 1e-3 <= a.x || a.bottom() + 1e-3 <= b.y || b.bottom() + 1e-3 <= a.y;
                    assert!(apart, "thumbnails never overlap");
                }
            }
            let (x0, x1) = (rs.iter().map(|q| q.x).fold(f32::MAX, f32::min), rs.iter().map(|q| q.right()).fold(f32::MIN, f32::max));
            let (y0, y1) = (rs.iter().map(|q| q.y).fold(f32::MAX, f32::min), rs.iter().map(|q| q.bottom()).fold(f32::MIN, f32::max));
            assert!(((x0 + x1) / 2.0 - boxr.cx()).abs() < 1e-3 && ((y0 + y1) / 2.0 - boxr.cy()).abs() < 1e-3, "the group is centred for {n} apps");
            assert!(((x0 - boxr.x) - (boxr.right() - x1)).abs() < 1e-3 && ((y0 - boxr.y) - (boxr.bottom() - y1)).abs() < 1e-3, "equal margins on opposite sides");
        }
        // A single app is centred; three apps put two on top and centre the third below.
        let one = folder_thumb_rects(boxr, 1);
        assert_eq!((one[0].cx(), one[0].cy()), (boxr.cx(), boxr.cy()));
        let three = folder_thumb_rects(boxr, 3);
        assert_eq!(three[0].cy(), three[1].cy());
        assert_eq!(three[2].cx(), boxr.cx());
        assert!(three[2].y > three[0].y);
        // More than nine apps show the first nine, never more.
        assert_eq!(folder_thumb_rects(boxr, 9).len(), 9);
    }

    #[test]
    fn dragging_an_app_out_hides_it_from_the_folder_it_leaves() {
        let mut st = state(vec![folder("f1", 3), folder("f2", 1)]);
        st.start_folder = Some("f1".into());
        let open = snapshot(&st, BODY_WIDTH, Some("f1"));
        let open_rect = open.panel.as_ref().unwrap().rect;
        st.start_drag = Some(StartDrag {
            key: "app:inside0".into(),
            source: StartSource::FolderApp { folder: "f1".into(), app: "inside0".into() },
            body: (0.0, 0.0),
            grab: (0.0, 0.0),
            target: StartTarget::TopGap(1),
            pending_merge: None,
        });
        // Folding away while the drag is still on: the panel keeps its geometry and every
        // other app, but the dragged app is gone from the card's content.
        st.start_folder = None;
        let old = snapshot_for_motion(&st, BODY_WIDTH, Some("f1"));
        let panel = old.panel.expect("the old folder content is still painted while it folds");
        assert_eq!(panel.rect, open_rect, "the card geometry does not jump");
        let apps: Vec<&str> = panel
            .tiles
            .iter()
            .filter_map(|t| match &t.kind {
                TileKind::App(id) => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(apps, ["inside1", "inside2"], "the dragged app is not drawn in the folder it leaves");
        assert_eq!(panel.tiles.len(), 3, "its empty place is kept so the other apps do not shift");

        // The folded folder's preview leaves it out too, and the next app fills the gap.
        let StartItem::Folder(f1) = &items(&st)[0] else { panic!("folder") };
        let StartItem::Folder(f2) = &items(&st)[1] else { panic!("folder") };
        assert_eq!(folder_preview_apps(&st, f1), ["inside1", "inside2"]);
        assert_eq!(folder_preview_apps(&st, f2), ["inside0"], "other folders are unaffected");
        let mut many = state(vec![folder("f1", 10)]);
        many.start_drag = Some(StartDrag {
            key: "app:inside0".into(),
            source: StartSource::FolderApp { folder: "f1".into(), app: "inside0".into() },
            body: (0.0, 0.0),
            grab: (0.0, 0.0),
            target: StartTarget::TopGap(0),
            pending_merge: None,
        });
        let StartItem::Folder(folder_many) = &items(&many)[0] else { panic!("folder") };
        let preview = folder_preview_apps(&many, folder_many);
        assert_eq!(preview.len(), 9, "at most nine thumbnails");
        assert_eq!(preview.first(), Some(&"inside1"));
        assert_eq!(preview.last(), Some(&"inside9"), "the tenth app takes the freed preview slot");

        // Once the drag is over (cancelled or dropped back inside) the app is shown again.
        st.start_drag = None;
        let StartItem::Folder(f1) = &items(&st)[0] else { panic!("folder") };
        assert_eq!(folder_preview_apps(&st, f1), ["inside0", "inside1", "inside2"]);
        // And a plain folder transition without a drag is unchanged.
        let plain = snapshot_for_motion(&st, BODY_WIDTH, Some("f1"));
        let plain_panel = plain.panel.expect("open folder");
        assert_eq!(plain_panel.tiles.len(), 3);
        assert!(plain_panel.tiles.iter().all(|t| matches!(t.kind, TileKind::App(_))));
    }

    #[test]
    fn adding_an_app_to_a_folder_gives_its_thumbnail_a_place_to_arrive() {
        let mut st = state(vec![folder("f1", 2), StartItem::App("d".into())]);
        let f1_of = |st: &State| match &items(st)[0] {
            StartItem::Folder(f) => f.clone(),
            _ => panic!("folder"),
        };
        // While the app is still held over the folder its preview is unchanged; the new
        // thumbnail is animated in once the drop actually adds it.
        st.start_drag = Some(StartDrag {
            key: "app:d".into(),
            source: StartSource::Top(1),
            body: (0.0, 0.0),
            grab: (0.0, 0.0),
            target: StartTarget::IntoFolder("f1".into()),
            pending_merge: None,
        });
        let f1 = f1_of(&st);
        assert_eq!(folder_preview_apps(&st, &f1), ["inside0", "inside1"]);

        let old = folder_thumb_layout(&f1.apps);
        let mut added = f1.apps.clone();
        added.push("d".into());
        let new = folder_thumb_layout(&added);
        assert_eq!(old.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["inside0", "inside1"]);
        assert_eq!(new.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["inside0", "inside1", "d"]);
        assert_ne!(old[0].1, new[0].1, "the old thumbnails glide to new places when the added one appears");
        assert_ne!(old[1].1, new[1].1);
        assert!(old.iter().all(|(id, _)| id != "d") && new.last().is_some_and(|(id, _)| id == "d"));

        // A folder with more than nine apps previews its newest nine, so an added app is
        // always visible there; a dragged-out app still never shows in its source folder.
        let many: Vec<String> = (0..11).map(|i| format!("a{i}")).collect();
        let slots = folder_thumb_layout(&many);
        assert_eq!(slots.len(), 9);
        assert_eq!(slots.first().map(|(id, _)| id.as_str()), Some("a2"));
        assert_eq!(slots.last().map(|(id, _)| id.as_str()), Some("a10"));
        let mut big = state(vec![folder("f1", 11)]);
        big.start_folder = Some("f1".into());
        big.start_drag = Some(StartDrag {
            key: "app:inside3".into(),
            source: StartSource::FolderApp { folder: "f1".into(), app: "inside3".into() },
            body: (0.0, 0.0),
            grab: (0.0, 0.0),
            target: StartTarget::TopGap(1),
            pending_merge: None,
        });
        let big_f1 = f1_of(&big);
        assert!(!folder_preview_apps(&big, &big_f1).contains(&"inside3"));
        let shown: Vec<String> = folder_thumb_targets(&big, &big_f1).into_iter().map(|(id, _)| id).collect();
        assert!(!shown.contains(&"inside3".to_string()), "the dragged-out app stays hidden even beyond nine");
    }

    #[test]
    fn returning_an_app_to_its_own_folder_brings_it_back_with_the_same_animation() {
        let mut st = state(vec![folder("f1", 3)]);
        st.start_drag = Some(StartDrag {
            key: "app:inside0".into(),
            source: StartSource::FolderApp { folder: "f1".into(), app: "inside0".into() },
            body: (0.0, 0.0),
            grab: (0.0, 0.0),
            target: StartTarget::TopGap(1),
            pending_merge: None,
        });
        let f1_of = |st: &State| match &items(st)[0] {
            StartItem::Folder(f) => f.clone(),
            _ => panic!("folder"),
        };
        let f1 = f1_of(&st);
        assert_eq!(folder_preview_apps(&st, &f1), ["inside1", "inside2"], "taken out: hidden in its folder");
        assert!(!drag_returns_to_folder(&st, "f1"));

        // Held back over its own folder: the preview shows it again and the old
        // thumbnails have to glide to the layout that makes room for it.
        st.start_drag.as_mut().unwrap().target = StartTarget::IntoFolder("f1".into());
        let f1 = f1_of(&st);
        assert!(drag_returns_to_folder(&st, "f1"));
        assert_eq!(folder_preview_apps(&st, &f1), ["inside0", "inside1", "inside2"]);
        let remaining: Vec<String> = f1.apps.iter().filter(|id| id.as_str() != "inside0").cloned().collect();
        let before = folder_thumb_layout(&remaining);
        let after = folder_thumb_targets(&st, &f1);
        assert_eq!(after.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["inside0", "inside1", "inside2"]);
        assert_eq!(before.len(), 2, "without it the preview has one slot fewer");
        assert_ne!(before[0].1, after[1].1, "the remaining thumbnails move over for the returned one");
        assert!(after.iter().any(|(id, _)| id == "inside0"));

        // Over another target it stays hidden; only its own folder brings it back.
        st.start_drag.as_mut().unwrap().target = StartTarget::IntoFolder("f2".into());
        let f1 = f1_of(&st);
        assert!(!drag_returns_to_folder(&st, "f1"));
        assert_eq!(folder_preview_apps(&st, &f1), ["inside1", "inside2"]);
        st.start_drag.as_mut().unwrap().target = StartTarget::TopGap(0);
        let f1 = f1_of(&st);
        assert!(!drag_returns_to_folder(&st, "f1"));
        assert_eq!(folder_preview_apps(&st, &f1), ["inside1", "inside2"]);
    }

    #[test]
    fn rename_controls_attach_to_the_right_of_the_folder_title_field() {
        let panel = rect(0.0, HEAD, BODY_WIDTH, panel_height(1));
        let (back, pill, _) = header_boxes(panel, 60.0);
        let (edit_back, edit_pill, _) = header_edit_boxes(panel, 60.0);
        assert_eq!((edit_back, edit_pill), (back, pill), "a short title field keeps its place while the controls attach to its right");
        assert!(edit_pill.right() + RENAME_CONTROLS_W < panel.right(), "the attached controls stay inside the card");
        // A long name gives the controls their room instead of running to the card edge.
        let (_, long, _) = header_edit_boxes(panel, 5000.0);
        assert!(long.right() + RENAME_CONTROLS_W < panel.right() - 10.0);
        assert!(long.x > back.right() + 20.0);
        let (_, normal_long, _) = header_boxes(panel, 5000.0);
        assert!(normal_long.w > long.w, "editing reserves room for the attached buttons");
        assert!((normal_long.cx() - panel.cx()).abs() < 1e-3);
        assert!((long.cx() - panel.cx()).abs() < 1e-3);
    }

    #[test]
    fn folder_title_is_centred_and_never_reaches_the_back_button() {
        let panel = rect(0.0, HEAD, BODY_WIDTH, panel_height(2));
        let (back, pill, text) = header_boxes(panel, 60.0);
        // Back stays at the left of the header.
        assert_eq!((back.x, back.y, back.w, back.h), (8.0, HEAD + 11.0, 30.0, 30.0));
        // The pill is only as wide as the name plus 10 on each side, centred on the whole menu.
        assert_eq!((pill.w, pill.h), (80.0, 30.0));
        assert_eq!(pill.cx(), panel.cx());
        assert_eq!((text.x, text.w), (pill.x + 10.0, 60.0));
        assert!(pill.x > back.right());

        // A very long name stops short of the back button with an 8px gap on both sides.
        let (back, pill, text) = header_boxes(panel, 5000.0);
        assert_eq!(pill.w, BODY_WIDTH - 2.0 * (8.0 + 30.0 + 8.0));
        assert_eq!(pill.cx(), panel.cx());
        assert_eq!(pill.x, back.right() + 8.0);
        assert_eq!(panel.right() - pill.right(), 8.0 + 30.0 + 8.0);
        assert_eq!((text.x, text.w), (pill.x + 10.0, pill.w - 20.0));
        assert!(text.x > back.right());
    }
}
