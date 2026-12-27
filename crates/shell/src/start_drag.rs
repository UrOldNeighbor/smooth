//! Dragging pinned apps and folders in Start, and the folders they make.
//!
//! Nothing is written to the settings until a drag ends on a valid target.
//! While dragging, the preview lives in `State::start_drag`; after the drop the
//! grid glides to its new places from `State::start_anim`.
use crate::app::{App, Tick};
use crate::overlay::Slot;
use crate::state::*;
use crate::views::start::{self, anim_targets, BODY_WIDTH, FOLDER_HOVER_MS, TILE};
use crate::views::topic;
use smooth_core::config::{normalize_start_items, Island, StartFolder, StartItem};
use smooth_core::rect;
use smooth_core::edit::TextBox;
use std::collections::HashSet;
use std::time::{Duration, Instant};

fn folder_pos(items: &[StartItem], id: &str) -> Option<usize> {
    items.iter().position(|item| matches!(item, StartItem::Folder(folder) if folder.id == id))
}

/// A thumbnail that has just appeared in a folder preview: small and transparent,
/// ready to grow into its slot.
fn birth_thumb(target: smooth_core::Rect) -> StartAnim {
    let birth = 0.55;
    let small = rect(target.cx() - target.w * birth / 2.0, target.cy() - target.h * birth / 2.0, target.w * birth, target.h * birth);
    let mut anim = StartAnim::new(small);
    anim.alpha.set(0.0);
    anim
}

fn next_folder_id(items: &[StartItem]) -> String {
    let mut used = HashSet::new();
    for item in items {
        if let StartItem::Folder(folder) = item {
            used.insert(folder.id.as_str());
        }
    }
    let mut n = 1;
    loop {
        let id = format!("f{n}");
        if !used.contains(id.as_str()) {
            return id;
        }
        n += 1;
    }
}

fn source_key(item: &StartItem) -> String {
    match item {
        StartItem::App(id) => format!("app:{id}"),
        StartItem::Folder(folder) => format!("folder:{}", folder.id),
    }
}

/// Apply one completed drag to a copy of the items. `None` means the target is
/// not a valid drop, so the caller keeps the old grid untouched.
pub fn apply_drop(original: &[StartItem], drag: &StartDrag) -> Option<Vec<StartItem>> {
    let mut out = original.to_vec();
    match &drag.source {
        StartSource::Top(index) => {
            let item = out.get(*index)?.clone();
            let is_folder = matches!(item, StartItem::Folder(_));
            match &drag.target {
                StartTarget::TopGap(gap) => {
                    out.remove(*index);
                    let at = (*gap).min(out.len());
                    out.insert(at, item);
                    normalize_start_items(&mut out);
                    Some(out)
                }
                StartTarget::IntoFolder(target) if !is_folder => {
                    let StartItem::App(app) = item else { return None };
                    out.remove(*index);
                    let at = folder_pos(&out, target)?;
                    let StartItem::Folder(folder) = &mut out[at] else { return None };
                    if folder.apps.contains(&app) {
                        return None;
                    }
                    folder.apps.push(app);
                    normalize_start_items(&mut out);
                    Some(out)
                }
                StartTarget::Merge(target) if !is_folder => {
                    let StartItem::App(app) = item else { return None };
                    if app == *target {
                        return None;
                    }
                    // The source app is gone from the top level before the target is found;
                    // target+source become a folder in the target's place.
                    out.remove(*index);
                    let at = out.iter().position(|item| matches!(item, StartItem::App(id) if id == target))?;
                    let StartItem::App(target_app) = out[at].clone() else { return None };
                    let id = next_folder_id(&out);
                    out[at] = StartItem::Folder(StartFolder { id, name: String::new(), apps: vec![target_app, app] });
                    normalize_start_items(&mut out);
                    Some(out)
                }
                _ => None,
            }
        }
        StartSource::FolderApp { folder: source_id, app } => {
            let from = folder_pos(&out, source_id)?;
            let StartItem::Folder(source_folder) = &out[from] else { return None };
            if !source_folder.apps.contains(app) {
                return None;
            }
            match &drag.target {
                StartTarget::FolderGap(gap) => {
                    let StartItem::Folder(folder) = &mut out[from] else { return None };
                    folder.apps.retain(|a| a != app);
                    let at = (*gap).min(folder.apps.len());
                    folder.apps.insert(at, app.clone());
                    normalize_start_items(&mut out);
                    Some(out)
                }
                StartTarget::TopGap(gap) => {
                    let StartItem::Folder(folder) = &mut out[from] else { return None };
                    folder.apps.retain(|a| a != app);
                    // The gap counts items before the folder dissolves, so insert first.
                    let at = (*gap).min(out.len());
                    out.insert(at, StartItem::App(app.clone()));
                    normalize_start_items(&mut out);
                    Some(out)
                }
                StartTarget::IntoFolder(target) if target != source_id => {
                    let StartItem::Folder(folder) = &mut out[from] else { return None };
                    folder.apps.retain(|a| a != app);
                    let at = folder_pos(&out, target)?;
                    if at == from {
                        return None;
                    }
                    let StartItem::Folder(folder) = &mut out[at] else { return None };
                    if folder.apps.contains(app) {
                        return None;
                    }
                    folder.apps.push(app.clone());
                    normalize_start_items(&mut out);
                    Some(out)
                }
                StartTarget::Merge(target) => {
                    let StartItem::Folder(folder) = &mut out[from] else { return None };
                    folder.apps.retain(|a| a != app);
                    let at = out.iter().position(|item| matches!(item, StartItem::App(id) if id == target))?;
                    if at == from {
                        return None;
                    }
                    let StartItem::App(target_app) = out[at].clone() else { return None };
                    if target_app == *app {
                        return None;
                    }
                    let id = next_folder_id(&out);
                    out[at] = StartItem::Folder(StartFolder { id, name: String::new(), apps: vec![target_app, app.clone()] });
                    normalize_start_items(&mut out);
                    Some(out)
                }
                _ => None,
            }
        }
    }
}

/// Whether a completed drop took an app out of the open folder, so that the folder
/// should fold away by itself with the usual closing transition.
fn leaves_open_folder(source: &StartSource, target: &StartTarget, open: Option<&str>, changed: bool) -> bool {
    changed
        && matches!(source, StartSource::FolderApp { folder, .. } if open == Some(folder.as_str()))
        && matches!(target, StartTarget::TopGap(_) | StartTarget::IntoFolder(_) | StartTarget::Merge(_))
}

/// Whether a drag of an app out of the open folder has moved past the folder card while
/// the folder is still open. The folder then folds away at once, with the drag continuing.
fn drag_left_folder(st: &State, x: f32, y: f32) -> bool {
    let Some(drag) = &st.start_drag else { return false };
    let StartSource::FolderApp { folder, .. } = &drag.source else { return false };
    if st.start_folder.as_deref() != Some(folder.as_str()) {
        return false;
    }
    let Some(panel) = start::snapshot(st, BODY_WIDTH, Some(folder.as_str())).panel else { return false };
    !panel.rect.contains(x, y)
}

impl App {
    /// Fold the open folder while an app is being dragged out of it; the drag stays alive.
    fn fold_folder_for_drag(&mut self) {
        self.set_field(None);
        self.clear_folder_edit_anim();
        self.st.start_folder = None;
        self.clear_start_motion();
        self.st.drafts.remove(&Field::FolderName);
        if self.st.field == Some(Field::FolderName) {
            self.st.field = None;
            self.dirty |= topic::EDIT;
        }
        self.dirty |= topic::VIEW;
    }

    /// The Start body point and its width for a pointer at `(x, y)` on screen `n`,
    /// and whether the pointer is in the visible body rather than its chrome.
    fn start_body_at(&self, n: usize, x: f32, y: f32) -> Option<((f32, f32), f32, bool)> {
        let screen = self.screens.get(n)?;
        let slot = [Slot::Pop, Slot::Sheet, Slot::Bar(Island::Pill)].into_iter().find(|slot| screen.surface(*slot).is_some_and(|s| s.what == What::Start))?;
        let surface = screen.surface(slot)?;
        let page_x = x - surface.rect.x;
        let page_y = y - surface.rect.y;
        let body = surface.page.body_point(page_x, page_y)?;
        let width = surface.page.body_width()?;
        let visible = surface.page.body_visible()?;
        Some((body, width, visible.contains(page_x, page_y)))
    }

    /// Fill or update `start_anim` from the current preview layout.
    fn sync_start_anim(&mut self, animate: bool) -> bool {
        let targets = anim_targets(&self.st);
        let now = Instant::now();
        let spring = animate.then(|| self.motion.follow()).flatten();
        let keys: HashSet<String> = targets.iter().map(|(key, _)| key.clone()).collect();
        let mut moving = false;
        for (key, r) in targets {
            let entry = self.st.start_anim.entry(key).or_insert_with(|| StartAnim::new(r));
            if animate {
                entry.move_to(now, r, spring);
                if !entry.settled(now) {
                    moving = true;
                }
            } else {
                entry.x.set(r.x);
                entry.y.set(r.y);
                entry.w.set(r.w);
                entry.h.set(r.h);
                entry.alpha.set(1.0);
            }
        }
        self.st.start_anim.retain(|key, _| keys.contains(key));
        moving
    }

    /// Start the thumbnail animation for folders that just gained an app from a drop:
    /// the old thumbnails keep their places, the added one starts small and transparent
    /// in its new slot, and the others glide to the new layout. Returns true if any
    /// folder was seeded.
    fn animate_added_to_folders(&mut self, before: &[StartItem], after: &[StartItem]) {
        for folder in after {
            let StartItem::Folder(new_folder) = folder else { continue };
            let Some(StartItem::Folder(old_folder)) = before.iter().find(|item| matches!(item, StartItem::Folder(f) if f.id == new_folder.id)) else { continue };
            let old_ids: Vec<&str> = old_folder.apps.iter().map(String::as_str).collect();
            if new_folder.apps.iter().all(|id| old_ids.contains(&id.as_str())) {
                continue;
            }
            let entry = self.st.folder_thumbs.entry(new_folder.id.clone()).or_default();
            entry.clear();
            for (app, cell) in start::folder_thumb_layout(&old_folder.apps) {
                entry.insert(app, StartAnim::new(cell));
            }
            for (app, target) in start::folder_thumb_layout(&new_folder.apps) {
                entry.entry(app).or_insert_with(|| birth_thumb(target));
            }
        }
    }

    /// Start the same thumbnail animation for an app that stays in its folder:
    /// its preview builds from the remaining apps up to the full folder, the
    /// returning app growing back into its slot. Used when an app taken out of a
    /// folder is held back over that folder, and when a drag ends without moving it.
    fn seed_folder_reappearing(&mut self, folder_id: &str, app: &str) -> bool {
        if self.st.start_folder.as_deref() == Some(folder_id) {
            return false;
        }
        if self.st.folder_thumbs.get(folder_id).is_some_and(|m| !m.is_empty()) {
            return false;
        }
        let items = start::items(&self.st);
        let Some(StartItem::Folder(folder)) = items.iter().find(|item| matches!(item, StartItem::Folder(f) if f.id == folder_id)) else { return false };
        if !folder.apps.iter().any(|own| own == app) {
            return false;
        }
        let remaining: Vec<String> = folder.apps.iter().filter(|own| own.as_str() != app).cloned().collect();
        let entry = self.st.folder_thumbs.entry(folder_id.to_string()).or_default();
        entry.clear();
        for (id, cell) in start::folder_thumb_layout(&remaining) {
            entry.insert(id, StartAnim::new(cell));
        }
        for (id, target) in start::folder_thumb_layout(&folder.apps) {
            entry.entry(id).or_insert_with(|| birth_thumb(target));
        }
        true
    }

    /// Seed the return animation when a folder's own app is held over that folder again.
    fn seed_folder_return(&mut self) -> bool {
        let Some((folder, app)) = self.st.start_drag.as_ref().and_then(|drag| match (&drag.source, &drag.target) {
            (StartSource::FolderApp { folder, app }, StartTarget::IntoFolder(target)) if folder == target => Some((folder.clone(), app.clone())),
            _ => None,
        }) else {
            return false;
        };
        self.seed_folder_reappearing(&folder, &app)
    }

    /// Advance the folder thumbnail animations: old thumbnails glide to their new
    /// places, an added one grows and fades into its slot, and one that no longer
    /// belongs to the preview fades out. Settled folders are forgotten. Returns true
    /// while any thumbnail is still moving.
    fn sync_folder_thumbs(&mut self, animate: bool) -> bool {
        if self.st.folder_thumbs.is_empty() {
            return false;
        }
        let now = Instant::now();
        let spring = animate.then(|| self.motion.follow()).flatten();
        let items = start::items(&self.st);
        let ids: Vec<String> = self.st.folder_thumbs.keys().cloned().collect();
        let mut moving = false;
        for id in ids {
            let Some(folder) = items.iter().find_map(|item| match item {
                StartItem::Folder(folder) if folder.id == id => Some(folder.clone()),
                _ => None,
            }) else {
                self.st.folder_thumbs.remove(&id);
                continue;
            };
            let targets = start::folder_thumb_targets(&self.st, &folder);
            let returning = start::drag_returns_to_folder(&self.st, &id);
            let entry = self.st.folder_thumbs.get_mut(&id).expect("active folder");
            for (app, target) in &targets {
                if let Some(anim) = entry.get_mut(app) {
                    anim.move_to(now, *target, spring);
                    anim.alpha.go(now, 1.0, spring);
                } else {
                    entry.insert(app.clone(), StartAnim::new(*target));
                }
            }
            let wanted: Vec<&str> = targets.iter().map(|(app, _)| app.as_str()).collect();
            let mut gone = Vec::new();
            for (app, anim) in entry.iter_mut() {
                if wanted.iter().any(|id| *id == app) {
                    continue;
                }
                anim.alpha.go(now, 0.0, spring);
                if anim.settled(now) {
                    gone.push(app.clone());
                }
            }
            for app in gone {
                entry.remove(&app);
            }
            if entry.values().any(|anim| !anim.settled(now)) {
                moving = true;
            } else if !returning {
                // While the app is held back over its own folder the settled map is
                // kept, so moving the pointer within the folder does not replay it.
                self.st.folder_thumbs.remove(&id);
            }
        }
        moving
    }

    pub(crate) fn wake_start_anim(&mut self, moving: bool) {
        if moving {
            self.after(Tick::StartAnim, 16);
        } else if let Some((_, at)) = self.st.start_drag.as_ref().and_then(|drag| drag.pending_merge.as_ref()) {
            let ms = at.saturating_duration_since(Instant::now()).as_millis().min(60_000) as u64;
            self.later(Tick::StartAnim, ms.max(1));
        } else {
            self.cancel(Tick::StartAnim);
        }
    }

    fn start_float(&self, drag: &StartDrag, width: f32) -> smooth_core::Rect {
        let cw = width / start::COLS as f32;
        smooth_core::rect(drag.body.0 - drag.grab.0, drag.body.1 - drag.grab.1, cw, TILE)
    }

    fn seed_float(&mut self, drag: &StartDrag) {
        let r = self.start_float(drag, BODY_WIDTH);
        self.st.start_anim.insert(drag.key.clone(), StartAnim::new(r));
    }

    /// Turn a press that moved far enough into a Start drag.
    pub(crate) fn begin_start_drag(&mut self, n: usize, x: f32, y: f32, source: StartSource) {
        // A folder opening or folding away owns the grid for the moment; a click waits for the next gesture.
        if self.screens.iter().any(|s| s.start_motion_active()) {
            return;
        }
        let Some((body, width, valid)) = self.start_body_at(n, x, y) else { return };
        let Some(origin) = start::source_rect(&self.st, width, &source) else { return };
        let all = start::items(&self.st);
        let key = match &source {
            StartSource::Top(index) => match all.get(*index) {
                Some(item) => source_key(item),
                None => return,
            },
            StartSource::FolderApp { app, .. } => format!("app:{app}"),
        };
        let grab = (body.0 - origin.x, body.1 - origin.y);
        self.st.start_anim.clear();
        self.st.folder_thumbs.clear();
        self.sync_start_anim(false);
        self.st.start_drag = Some(StartDrag { source, key, body, grab, target: StartTarget::None, pending_merge: None });
        self.update_start_drag_at(body, width, valid);
        self.dirty |= topic::VIEW;
    }

    fn update_start_drag_at(&mut self, body: (f32, f32), width: f32, valid: bool) {
        let Some(drag) = self.st.start_drag.as_mut() else { return };
        drag.body = body;
        let hit = valid.then(|| start::drop_hit(&self.st, width, body.0, body.1));
        let now = Instant::now();
        let Some(drag) = self.st.start_drag.as_mut() else { return };
        let Some(hit) = hit else {
            drag.pending_merge = None;
            drag.target = StartTarget::None;
            let moving = self.sync_start_anim(true);
            let thumbs = self.sync_folder_thumbs(true);
            self.wake_start_anim(moving || thumbs);
            self.dirty |= topic::VIEW;
            return;
        };
        if let Some(candidate) = hit.merge {
            if matches!(&drag.target, StartTarget::Merge(id) if id == &candidate) {
                drag.pending_merge = None;
            } else if drag.pending_merge.as_ref().is_some_and(|(id, _)| id == &candidate) {
                drag.target = hit.target;
            } else {
                drag.pending_merge = Some((candidate, now + Duration::from_millis(FOLDER_HOVER_MS)));
                drag.target = hit.target;
            }
        } else {
            drag.pending_merge = None;
            drag.target = hit.target;
        }
        let _ = self.seed_folder_return();
        let moving = self.sync_start_anim(true);
        let thumbs = self.sync_folder_thumbs(true);
        self.wake_start_anim(moving || thumbs);
        self.dirty |= topic::VIEW;
    }

    pub(crate) fn move_start_drag(&mut self, n: usize, x: f32, y: f32) {
        let Some((body, width, valid)) = self.start_body_at(n, x, y) else {
            self.cancel_start_drag();
            return;
        };
        if drag_left_folder(&self.st, body.0, body.1) {
            self.fold_folder_for_drag();
        }
        self.update_start_drag_at(body, width, valid);
    }

    /// Release the pointer: apply the drop if valid, otherwise put everything back.
    pub(crate) fn finish_start_drag(&mut self, n: usize, x: f32, y: f32) {
        if self.st.start_drag.is_none() {
            return;
        }
        if self.panel() != Some(&What::Start) {
            self.cancel_start_drag();
            return;
        }
        let Some((body, width, valid)) = self.start_body_at(n, x, y) else {
            self.cancel_start_drag();
            return;
        };
        self.update_start_drag_at(body, width, valid);
        let Some(drag) = self.st.start_drag.take() else { return };
        let before_folder = self.st.start_folder.clone();
        let items = start::items(&self.st);
        let new_items = apply_drop(&items, &drag);
        let moved_out = leaves_open_folder(&drag.source, &drag.target, before_folder.as_deref(), new_items.as_ref().is_some_and(|new| new != &items));
        self.seed_float(&drag);
        if let Some(new_items) = new_items {
            if new_items != items {
                self.animate_added_to_folders(&items, &new_items);
                self.set(|c| c.bar.start_pins = Some(new_items));
            }
        }
        if let StartSource::FolderApp { folder, app } = &drag.source {
            // A drag that ended without taking the app out of its folder brings its
            // thumbnail back into the folder preview with the same growth animation.
            let _ = self.seed_folder_reappearing(folder, app);
        }
        if self.st.start_folder != before_folder || self.st.start_folder.as_deref().is_some_and(|id| !start::has_folder(&self.st, id)) {
            self.st.start_folder = None;
            self.st.start_drag = None;
            self.clear_start_motion();
            self.st.drafts.remove(&Field::FolderName);
            if self.st.field == Some(Field::FolderName) {
                self.st.field = None;
                self.clear_folder_edit_anim();
                self.dirty |= topic::EDIT;
            }
            self.cancel(Tick::StartAnim);
        } else if moved_out {
            // An app was dropped outside its open folder: fold the folder away through
            // the normal folder-close transition, exactly as if it was clicked outside.
            self.st.start_folder = None;
            self.st.start_drag = None;
            self.clear_start_motion();
            self.st.drafts.remove(&Field::FolderName);
            if self.st.field == Some(Field::FolderName) {
                self.st.field = None;
                self.clear_folder_edit_anim();
                self.dirty |= topic::EDIT;
            }
            self.cancel(Tick::StartAnim);
        } else {
            let moving = self.sync_start_anim(true);
            let thumbs = self.sync_folder_thumbs(true);
            self.wake_start_anim(moving || thumbs);
        }
        self.dirty |= topic::VIEW;
    }

    pub(crate) fn cancel_start_drag(&mut self) {
        let Some(drag) = self.st.start_drag.take() else { return };
        self.seed_float(&drag);
        if let StartSource::FolderApp { folder, app } = &drag.source {
            let _ = self.seed_folder_reappearing(folder, app);
        }
        let moving = self.sync_start_anim(true);
        let thumbs = self.sync_folder_thumbs(true);
        self.wake_start_anim(moving || thumbs);
        self.dirty |= topic::VIEW;
    }

    /// Called every 16 ms while dragged tiles glide to their places, or when a folder hover is due.
    /// Folder opening, closing and switching are compositor animations and need no tick.
    pub(crate) fn start_anim_tick(&mut self) {
        if self.panel() != Some(&What::Start) {
            self.clear_start_motion();
            return;
        }
        // Search covers the grid; a drag behind it has no business running on.
        if !self.st.draft(Field::Search).trim().is_empty() {
            self.clear_start_motion();
            return;
        }
        let now = Instant::now();
        let mut changed = false;
        if let Some(drag) = self.st.start_drag.as_mut() {
            if let Some((_, ready)) = drag.pending_merge {
                if now >= ready {
                    let (id, _) = drag.pending_merge.take().unwrap();
                    if !matches!(&drag.target, StartTarget::Merge(old) if old == &id) {
                        drag.target = StartTarget::Merge(id);
                        changed = true;
                    }
                }
            }
        }
        let drag_moving = if self.st.start_drag.is_some() { self.sync_start_anim(true) } else { false };
        let thumbs_moving = self.sync_folder_thumbs(true);
        // After a drop the dragged tile and its neighbours still glide from start_anim;
        // keep repainting until every entry has settled, even though the drag is over.
        let settling = self.st.start_anim.values().any(|a| !a.settled(now));
        if changed || drag_moving || settling || thumbs_moving {
            self.dirty |= topic::VIEW;
        }
        self.wake_start_anim(drag_moving || settling || thumbs_moving);
    }

    /// Open a folder in Start, close it with `None`, or switch straight to another folder.
    /// This only changes the state: the Start panel's key now names another page, and the
    /// shell's stock transition does the rest — the glass height springs in the compositor
    /// and the page cross-fades. Repeated clicks retarget that same spring.
    pub(crate) fn open_start_folder(&mut self, id: Option<String>) {
        self.set_field(None);
        let id = id.filter(|id| start::has_folder(&self.st, id));
        if self.st.start_folder == id {
            return;
        }
        self.clear_folder_edit_anim();
        self.st.start_folder = id.clone();
        self.st.start_drag = None;
        self.clear_start_motion();
        self.st.drafts.remove(&Field::FolderName);
        if let Some(id) = &id {
            let name = start::folder(&self.st, id).map_or(String::new(), |folder| folder.name);
            self.st.drafts.insert(Field::FolderName, TextBox::new(&name));
        }
        self.dirty |= topic::VIEW | topic::EDIT;
    }

    /// Escape in the folder name field: drop the edit, keep the stored name.
    pub(crate) fn cancel_start_folder_edit(&mut self) {
        let Some(id) = self.st.start_folder.clone() else { return };
        let name = start::folder(&self.st, &id).map_or(String::new(), |folder| folder.name);
        self.st.drafts.insert(Field::FolderName, TextBox::new(&name));
        self.st.field = None;
        self.retract_folder_edit_anim();
        self.dirty |= topic::EDIT | topic::VIEW;
    }

    /// Store a folder's new name; an empty name falls back to the localized default.
    pub(crate) fn rename_start_folder(&mut self, name: &str) {
        let Some(id) = self.st.start_folder.clone() else { return };
        let name: String = name.trim().chars().take(64).collect();
        let mut items = start::items(&self.st);
        let mut changed = false;
        for item in &mut items {
            if let StartItem::Folder(folder) = item {
                if folder.id == id && folder.name != name {
                    folder.name = name.clone();
                    changed = true;
                }
            }
        }
        if changed {
            self.set(|c| c.bar.start_pins = Some(items));
        }
    }

    /// Forget the tile glide of a drag without playing anything else (closing the panel, search).
    pub(crate) fn clear_start_motion(&mut self) {
        self.cancel(Tick::StartAnim);
        self.st.start_anim.clear();
        self.st.folder_thumbs.clear();
    }

    /// Forget transient Start state when the panel closes or opens anew.
    pub(crate) fn reset_start_transient(&mut self) {
        self.st.start_folder = None;
        self.st.start_drag = None;
        self.clear_start_motion();
        self.st.drafts.remove(&Field::FolderName);
        if self.st.field == Some(Field::FolderName) {
            self.st.field = None;
        }
        self.clear_folder_edit_anim();
        self.cancel(Tick::StartAnim);
    }

    /// Close an open folder that disappeared through normalization or removal.
    pub(crate) fn sync_start_folder(&mut self) {
        if self.st.start_folder.as_deref().is_some_and(|id| !start::has_folder(&self.st, id)) {
            self.st.start_folder = None;
            self.st.start_drag = None;
            self.clear_start_motion();
            self.st.drafts.remove(&Field::FolderName);
            if self.st.field == Some(Field::FolderName) {
                self.st.field = None;
                self.clear_folder_edit_anim();
                self.dirty |= topic::EDIT;
            }
            self.cancel(Tick::StartAnim);
            self.dirty |= topic::VIEW;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::start::{drop_hit, BODY_WIDTH, HEAD, TILE};
    use smooth_core::config::Config;

    fn app(id: &str) -> StartItem {
        StartItem::App(id.into())
    }
    fn folder(id: &str, apps: &[&str]) -> StartItem {
        StartItem::Folder(StartFolder { id: id.into(), name: String::new(), apps: apps.iter().map(|a| a.to_string()).collect() })
    }
    fn state(items: Vec<StartItem>) -> State {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, polish: false, russian: false, accent: None };
        let mut cfg = Config::default();
        cfg.bar.start_pins = Some(items);
        State::new(cfg, look)
    }
    fn drag(source: StartSource, target: StartTarget) -> StartDrag {
        StartDrag { key: String::new(), source, body: (0.0, 0.0), grab: (0.0, 0.0), target, pending_merge: None }
    }

    #[test]
    fn dragging_an_app_past_the_panel_edge_folds_the_folder_while_dragging() {
        let mut st = state(vec![folder("f1", &["a", "b"]), app("c")]);
        st.start_folder = Some("f1".into());
        let panel = start::snapshot(&st, BODY_WIDTH, Some("f1")).panel.unwrap().rect;
        st.start_drag = Some(drag(StartSource::FolderApp { folder: "f1".into(), app: "a".into() }, StartTarget::None));
        assert!(!drag_left_folder(&st, panel.cx(), panel.cy()), "inside the card");
        assert!(!drag_left_folder(&st, panel.x + 1.0, panel.bottom() - 1.0), "just inside the card edge");
        assert!(drag_left_folder(&st, panel.cx(), panel.bottom() + 1.0), "below the card");
        assert!(drag_left_folder(&st, panel.cx(), panel.y - 1.0), "above the card");
        st.start_folder = None;
        assert!(!drag_left_folder(&st, panel.cx(), panel.bottom() + 1.0), "folder is already closed");
        let mut top = state(vec![folder("f1", &["a", "b"]), app("c")]);
        top.start_folder = Some("f1".into());
        top.start_drag = Some(drag(StartSource::Top(0), StartTarget::None));
        assert!(!drag_left_folder(&top, panel.cx(), panel.bottom() + 1.0), "dragging the folder itself");
    }

    #[test]
    fn dragging_an_app_out_of_the_open_folder_folds_the_folder() {
        let source = StartSource::FolderApp { folder: "f1".into(), app: "a".into() };
        let moved = leaves_open_folder(&source, &StartTarget::TopGap(2), Some("f1"), true);
        assert!(moved, "to the top-level grid");
        assert!(leaves_open_folder(&source, &StartTarget::IntoFolder("f2".into()), Some("f1"), true), "into another folder");
        assert!(leaves_open_folder(&source, &StartTarget::Merge("b".into()), Some("f1"), true), "merged with a top-level app");
        assert!(!leaves_open_folder(&source, &StartTarget::FolderGap(2), Some("f1"), true), "reordering stays in the folder");
        assert!(!leaves_open_folder(&source, &StartTarget::TopGap(2), Some("f2"), true), "another folder is open");
        assert!(!leaves_open_folder(&source, &StartTarget::TopGap(2), Some("f1"), false), "unchanged grid");
        assert!(!leaves_open_folder(&source, &StartTarget::TopGap(2), None, true), "no open folder");
    }

    #[test]
    fn top_apps_reorder_across_rows_and_can_make_folders() {
        let items = vec![app("a"), app("b"), app("c"), app("d"), app("e"), app("f"), app("g")];
        let got = apply_drop(&items, &drag(StartSource::Top(0), StartTarget::TopGap(6))).unwrap();
        let ids: Vec<String> = got
            .iter()
            .map(|i| match i {
                StartItem::App(id) => id.clone(),
                _ => panic!("not an app"),
            })
            .collect();
        assert_eq!(ids, ["b", "c", "d", "e", "f", "g", "a"]);
        let got = apply_drop(&items, &drag(StartSource::Top(6), StartTarget::TopGap(0))).unwrap();
        let ids: Vec<String> = got
            .iter()
            .map(|i| match i {
                StartItem::App(id) => id.clone(),
                _ => panic!("not an app"),
            })
            .collect();
        assert_eq!(ids, ["g", "a", "b", "c", "d", "e", "f"]);

        let got = apply_drop(&items[..3], &drag(StartSource::Top(0), StartTarget::Merge("b".into()))).unwrap();
        assert_eq!(got, vec![StartItem::Folder(StartFolder { id: "f1".into(), name: String::new(), apps: vec!["b".into(), "a".into()] }), app("c")]);
        let got = apply_drop(&got, &drag(StartSource::Top(1), StartTarget::IntoFolder("f1".into()))).unwrap();
        assert_eq!(got, vec![StartItem::Folder(StartFolder { id: "f1".into(), name: String::new(), apps: vec!["b".into(), "a".into(), "c".into()] })]);
    }

    #[test]
    fn folder_apps_reorder_leave_and_join_without_duplicates() {
        let items = vec![folder("f1", &["a", "b", "c"]), app("d")];
        let got = apply_drop(&items, &drag(StartSource::FolderApp { folder: "f1".into(), app: "b".into() }, StartTarget::FolderGap(0))).unwrap();
        assert_eq!(got[0], folder("f1", &["b", "a", "c"]));
        let got = apply_drop(&items, &drag(StartSource::FolderApp { folder: "f1".into(), app: "b".into() }, StartTarget::FolderGap(2))).unwrap();
        assert_eq!(got[0], folder("f1", &["a", "c", "b"]));

        // Moving one of two apps out dissolves the source folder in place and keeps the other app first.
        let two = vec![folder("f1", &["a", "b"]), app("c")];
        let got = apply_drop(&two, &drag(StartSource::FolderApp { folder: "f1".into(), app: "a".into() }, StartTarget::TopGap(1))).unwrap();
        assert_eq!(got, vec![app("b"), app("a"), app("c")]);

        let two_folders = vec![folder("f1", &["a", "b"]), folder("f2", &["c", "d"])];
        let got = apply_drop(&two_folders, &drag(StartSource::FolderApp { folder: "f1".into(), app: "a".into() }, StartTarget::IntoFolder("f2".into()))).unwrap();
        assert_eq!(got, vec![app("b"), folder("f2", &["c", "d", "a"])]);

        let three = vec![folder("f1", &["a", "b", "c"]), app("d")];
        let got = apply_drop(&three, &drag(StartSource::FolderApp { folder: "f1".into(), app: "a".into() }, StartTarget::IntoFolder("f1".into())));
        assert!(got.is_none(), "a folder cannot receive its own app as another folder");
        let got = apply_drop(&three, &drag(StartSource::FolderApp { folder: "f1".into(), app: "a".into() }, StartTarget::Merge("d".into()))).unwrap();
        assert_eq!(got, vec![folder("f1", &["b", "c"]), StartItem::Folder(StartFolder { id: "f2".into(), name: String::new(), apps: vec!["d".into(), "a".into()] })]);
    }

    #[test]
    fn folders_only_reorder_and_never_nest() {
        let items = vec![folder("f1", &["a", "b"]), app("c"), folder("f2", &["d", "e"])];
        let got = apply_drop(&items, &drag(StartSource::Top(0), StartTarget::TopGap(2))).unwrap();
        assert_eq!(got, vec![app("c"), folder("f2", &["d", "e"]), folder("f1", &["a", "b"])]);
        for target in [StartTarget::IntoFolder("f2".into()), StartTarget::Merge("c".into()), StartTarget::FolderGap(0)] {
            assert!(apply_drop(&items, &drag(StartSource::Top(0), target)).is_none());
        }
    }

    #[test]
    fn preview_slots_shift_neighbours_and_keep_panel_height() {
        use crate::views::start::anim_targets;
        use std::collections::HashMap;
        let mut st = state(vec![app("a"), app("b"), app("c"), app("d"), app("e"), app("f"), app("g")]);
        let cw = BODY_WIDTH / 6.0;
        let mut d = drag(StartSource::Top(0), StartTarget::TopGap(6));
        d.key = "app:a".into();
        st.start_drag = Some(d);
        let targets: HashMap<_, _> = anim_targets(&st).into_iter().collect();
        assert!(!targets.contains_key("app:a"));
        assert_eq!(targets["app:b"].x, 0.0);
        assert_eq!(targets["app:g"].y, HEAD);
        assert_eq!((targets["@start-slot"].x, targets["@start-slot"].y), (0.0, HEAD + TILE));

        st.start_drag.as_mut().unwrap().target = StartTarget::Merge("g".into());
        let targets: HashMap<_, _> = anim_targets(&st).into_iter().collect();
        assert!(!targets.contains_key("@start-slot"));
        assert_eq!(targets["app:b"].x, cw);
        assert_eq!(targets["app:g"].y, HEAD + TILE);

        let mut st = state(vec![folder("f1", &["a", "b", "c"]), app("d")]);
        st.start_folder = Some("f1".into());
        let mut d = drag(StartSource::FolderApp { folder: "f1".into(), app: "a".into() }, StartTarget::FolderGap(1));
        d.key = "app:a".into();
        st.start_drag = Some(d);
        let targets: HashMap<_, _> = anim_targets(&st).into_iter().collect();
        assert!(targets.contains_key("@start-panel"));
        assert!(!targets.contains_key("app:a"));
        assert_eq!((targets["app:b"].x, targets["app:c"].x), (0.0, cw * 2.0));
        assert_eq!(targets["@start-folder-slot"].x, cw);
        assert_eq!(targets["@start-folder-slot"].y, HEAD + 8.0 + 36.0);
    }
    #[test]
    fn hit_testing_matches_cells_gaps_and_folder_targets() {
        let mut st = state(vec![app("a"), app("b"), app("c"), app("d"), app("e"), app("f"), app("g")]);
        let cw = BODY_WIDTH / 6.0;
        let row0 = HEAD + 20.0;
        let row1 = HEAD + TILE + 20.0;
        st.start_drag = Some(drag(StartSource::Top(0), StartTarget::None));
        let hit = drop_hit(&st, BODY_WIDTH, cw * 1.8, row0);
        assert_eq!((hit.target, hit.merge), (StartTarget::TopGap(1), Some("b".into())));
        let hit = drop_hit(&st, BODY_WIDTH, cw * 0.2, row1);
        assert_eq!((hit.target, hit.merge), (StartTarget::TopGap(5), Some("g".into())));
        let hit = drop_hit(&st, BODY_WIDTH, cw * 0.2, row0);
        assert_eq!((hit.target, hit.merge), (StartTarget::TopGap(0), None), "own cell keeps its place");
        assert_eq!(drop_hit(&st, BODY_WIDTH, -5.0, row0).target, StartTarget::None);

        let mut st = state(vec![folder("f1", &["a", "b"]), app("c"), app("d")]);
        st.start_folder = Some("f1".into());
        st.start_drag = Some(drag(StartSource::Top(2), StartTarget::None));
        let hit = drop_hit(&st, BODY_WIDTH, cw * 0.5, HEAD + 60.0);
        assert_eq!(hit.target, StartTarget::IntoFolder("f1".into()));
        // Top app dragged over the open folder's contents joins it too.
        st.start_drag = Some(drag(StartSource::Top(1), StartTarget::None));
        let hit = drop_hit(&st, BODY_WIDTH, cw * 1.5, HEAD + 100.0);
        assert_eq!(hit.target, StartTarget::IntoFolder("f1".into()));

        st.start_drag = Some(drag(StartSource::FolderApp { folder: "f1".into(), app: "a".into() }, StartTarget::None));
        let hit = drop_hit(&st, BODY_WIDTH, cw * 0.8, HEAD + 100.0);
        assert_eq!(hit.target, StartTarget::FolderGap(0));
        let hit = drop_hit(&st, BODY_WIDTH, cw * 1.8, HEAD + 100.0);
        assert_eq!(hit.target, StartTarget::FolderGap(1));

        st.start_drag = Some(drag(StartSource::FolderApp { folder: "f1".into(), app: "a".into() }, StartTarget::None));
        let hit = drop_hit(&st, BODY_WIDTH, cw * 5.0, HEAD + 8.0 + 36.0 + TILE + 8.0 + 20.0);
        assert_eq!(hit.target, StartTarget::TopGap(3), "out in the empty cells after the last top item lands at the end");

        let mut st = state(vec![folder("f1", &["a", "b"])]);
        st.start_folder = Some("f1".into());
        st.start_drag = Some(drag(StartSource::FolderApp { folder: "f1".into(), app: "a".into() }, StartTarget::None));
        let hit = drop_hit(&st, BODY_WIDTH, 10.0, HEAD + 8.0 + 36.0 + TILE + 8.0 + 20.0);
        assert_eq!(hit.target, StartTarget::TopGap(1), "even the only folder lets an app be pulled out below it");
        let got = apply_drop(&start::items(&st), &drag(StartSource::FolderApp { folder: "f1".into(), app: "a".into() }, hit.target)).unwrap();
        assert_eq!(got, vec![app("b"), app("a")]);
    }
}
