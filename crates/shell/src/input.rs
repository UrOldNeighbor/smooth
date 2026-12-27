//! The mouse and the keyboard.
use crate::acts::At;
use crate::app::{App, Tick};
use crate::overlay::{Cargo, Panel, Side, Slot};
use crate::state::*;
use crate::surface::{Place, Poke};
use crate::ui::Role;
use crate::uia::Ask;
use crate::views::{bar, quick, topic};
use crate::win::{self, Button, Ev};
use smooth_core::config::{Bar, Island};
use smooth_core::edit::{Move, TextBox};
use smooth_core::i18n::tr;
use smooth_core::layout::{drop_index, move_item};
use smooth_core::{rect, Rect};
use smooth_platform::{audio, clipboard, keys, taskbar, util, wins};
use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// What the held mouse button is doing. Screens are given by their input window.
pub enum Grab {
    None,
    /// Pressed on a place; it counts when released on the same one.
    Press {
        win: isize,
        slot: Slot,
        place: Place,
        label: String,
        button: Button,
        x: f32,
        y: f32,
        drag: Option<String>,
        start: Option<StartSource>,
        take: Option<u64>,
    },
    /// The slider and its box, and whether it is one of the thick ones.
    Slide(Slide, Rect, bool),
    Text(Field, Slot),
    /// An app being moved along the bar.
    App(String, isize),
    /// A pinned app, folder or folder app being moved in Start.
    Start,
    Island(Island),
    /// A window hanging on the pointer by its picture.
    Window,
    /// A tray icon being reordered in its group.
    Tray(TrayDragGrab),
}

/// Where a tray drag started and which icon it carries (stable key, not a list index).
pub struct TrayDragGrab {
    pub n: usize,
    pub slot: Slot,
    pub zone: TrayZone,
    pub key: String,
    /// Foreground app to give the keyboard back to after a bar drag, or 0.
    pub restore: isize,
}

/// Pointer travel that turns a click into a drag.
const APP_DRAG: f32 = 5.0;
const START_DRAG: f32 = 5.0;
const ISLAND_DRAG: f32 = 9.0;
const TAKE_DRAG: f32 = 6.0;
const TRAY_DRAG: f32 = 6.0;
/// A click on a preview may be a hurried one.
const WINDOW_DRAG: f32 = 14.0;
/// How far one notch of the wheel scrolls.
const NOTCH: f32 = 92.0;

fn tray_slots_bounds(slots: &[Rect]) -> Option<Rect> {
    let first = *slots.first()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.right(), first.bottom());
    for r in slots.iter().skip(1) {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.right());
        y1 = y1.max(r.bottom());
    }
    Some(rect(x0 - 6.0, y0 - 6.0, x1 - x0 + 12.0, y1 - y0 + 12.0))
}

fn tray_point_inside(b: Rect, at: (f32, f32)) -> bool {
    b.contains(at.0, at.1)
}

/// Insertion gap in the background tray grid: the row follows the pointer's height,
/// and inside that row the gap follows its horizontal position.
fn tray_grid_gap(slots: &[Rect], at: (f32, f32)) -> usize {
    const COLS: usize = 8;
    if slots.is_empty() {
        return 0;
    }
    let rows = slots.len().div_ceil(COLS);
    let row = (0..rows)
        .min_by(|a, b| (slots[*a * COLS].cy() - at.1).abs().total_cmp(&(slots[*b * COLS].cy() - at.1).abs()))
        .unwrap_or(0);
    let start = row * COLS;
    let end = (start + COLS).min(slots.len());
    start + slots[start..end].iter().filter(|r| r.cx() < at.0).count()
}

/// Builds the new full saved order after moving `key` to `gap` in the visible order.
/// Keys that are temporarily absent keep their exact positions in the list.
fn tray_order_with_gap(order: &[String], keys: &[String], key: &str, gap: usize) -> Option<Vec<String>> {
    let pos = keys.iter().position(|k| k == key)?;
    if gap == pos || gap == pos + 1 || keys.is_empty() {
        return None;
    }
    let reduced = if gap > pos { gap - 1 } else { gap }.min(keys.len().saturating_sub(1));
    let mut new_keys = keys.to_vec();
    new_keys.remove(pos);
    new_keys.insert(reduced.min(new_keys.len()), key.to_string());
    let slots: Vec<usize> = order.iter().enumerate().filter(|(_, k)| keys.contains(k)).map(|(i, _)| i).collect();
    let mut next = order.to_vec();
    for (at, new_key) in slots.into_iter().zip(new_keys) {
        next[at] = new_key;
    }
    (next != order).then_some(next)
}

/// Moves the icons of one tray group to their targets, births new ones and fades out
/// removed ones. The dragged icon snaps to the pointer's ghost slot instead of lagging.
fn sync_tray_map(map: &mut HashMap<String, StartAnim>, targets: &[(String, Rect)], snap: Option<&str>, now: Instant, spring: Option<smooth_motion::Spring>) -> bool {
    for (key, target) in targets {
        let sp = if snap == Some(key.as_str()) { None } else { spring };
        if let Some(anim) = map.get_mut(key) {
            let same = [anim.x.target(), anim.y.target(), anim.w.target(), anim.h.target()].into_iter().zip([target.x, target.y, target.w, target.h]).all(|(a, b)| (a - b).abs() < 1e-3);
            if !same {
                anim.move_to(now, *target, sp);
            }
            if (anim.alpha.target() - 1.0).abs() > 1e-3 {
                anim.alpha.go(now, 1.0, sp);
            }
        } else {
            let birth = 0.6;
            let small = rect(target.cx() - target.w * birth / 2.0, target.cy() - target.h * birth / 2.0, target.w * birth, target.h * birth);
            let mut anim = StartAnim::new(small);
            anim.alpha.set(0.0);
            anim.move_to(now, *target, sp);
            anim.alpha.go(now, 1.0, sp);
            map.insert(key.clone(), anim);
        }
    }
    let wanted: Vec<&str> = targets.iter().map(|(k, _)| k.as_str()).collect();
    let mut gone = Vec::new();
    for (key, anim) in map.iter_mut() {
        if wanted.contains(&key.as_str()) {
            continue;
        }
        // Start leaving once, around the place the icon had reached; the rest of the fade
        // keeps that same target so it does not shrink or restart every frame.
        if anim.alpha.target() > 1e-3 {
            let (tx, ty, tw, th) = (anim.x.target(), anim.y.target(), anim.w.target(), anim.h.target());
            let birth = 0.6;
            let small = rect(tx + tw * (1.0 - birth) / 2.0, ty + th * (1.0 - birth) / 2.0, tw * birth, th * birth);
            anim.move_to(now, small, spring);
            anim.alpha.go(now, 0.0, spring);
        }
        if anim.settled(now) {
            gone.push(key.clone());
        }
    }
    for key in gone {
        map.remove(&key);
    }
    map.values().any(|a| !a.settled(now))
}

impl App {
    fn index(&self, win: isize) -> Option<usize> {
        self.screens.iter().position(|s| s.input == win)
    }

    pub fn input(&mut self, e: Ev) {
        match e {
            Ev::Move(h, x, y) => self.moved(h, x, y),
            Ev::Leave(h) => {
                // Automatic checks only pretend to have a pointer, so Windows says it is not here.
                if matches!(self.grab, Grab::None) && !self.run.hands_off {
                    if let Some(n) = self.index(h) {
                        self.point(n, None);
                    }
                }
            }
            Ev::Press(h, b, x, y) => self.press(h, b, x, y),
            Ev::Release(h, b, x, y) => self.release(h, b, x, y),
            // Letting go ourselves also reports this, perhaps after the next press.
            Ev::Lost if !win::captured() => self.let_go(),
            Ev::Wheel(h, d, x, y) => self.wheel(h, d, x, y),
            Ev::Key(k) => self.key_down(k),
            Ev::Char(c) => self.typed(c),
            Ev::Ime(ime) => self.ime(ime),
            _ => {}
        }
    }

    // The mouse.

    /// The pointer moved on screen `n`; if the bar is away, see whether it is being called.
    fn at_the_edge(&mut self, n: usize) {
        // What is full screen has the edge to itself: a video has buttons there, and in a game the
        // pointer goes anywhere without being seen.
        if self.screens[n].side == Side::Here || self.waiting(Tick::Reveal) || self.covered.contains(&self.screens[n].m.id) {
            return;
        }
        // While the bar is away, a panel in the middle of the screen hears the pointer too.
        if !self.at_edge(&self.screens[n]) {
            return;
        }
        let x = self.screens[n].point(self.last.0 - self.screens[n].m.x, 0).0;
        self.screens[n].touched(&self.st, self.motion, x);
        self.after(Tick::Reveal, 30);
    }
    fn moved(&mut self, h: isize, sx: i32, sy: i32) {
        let Some(n) = self.index(h) else { return };
        let pos = (sx, sy);
        self.last = pos;
        if self.switch_cursor.is_some() && pointer_moved(&mut self.switch_cursor, pos) && matches!(self.hover, Some((_, Slot::Sheet, _))) {
            // Re-evaluate hover if a synthetic move already cached the spot under the still cursor.
            self.hover = None;
        }
        if matches!(self.grab, Grab::Window) {
            return self.haul();
        }
        self.at_the_edge(n);
        let (x, y) = self.screens[n].desktop_point(sx, sy);
        match &self.grab {
            Grab::None => {
                self.point(n, Some((x, y)));
                self.point_clip();
            }
            Grab::Press { slot, place, x: px, y: py, take: Some(id), button: Button::Left, .. } => {
                if (x - px).hypot(y - py) > TAKE_DRAG {
                    let (id, slot, place, scale) = (*id, *slot, *place, self.screens[n].scale);
                    self.grab = Grab::None;
                    self.squeeze(n, slot, false);
                    self.feel(n, slot, place, None);
                    self.point(n, None);
                    self.take_out(id, scale);
                }
            }
            Grab::Press { slot, place, x: px, y: py, drag, start, button, .. } => {
                let far = (x - px).hypot(y - py);
                if *button != Button::Left {
                    return;
                }
                if far > TRAY_DRAG {
                    let tray_key = match self.screens[n].spot(*slot, *place) {
                        Some((s, _)) if matches!(s.act, Act::Tray(_)) => s.drag.clone(),
                        _ => None,
                    };
                    if let Some(key) = tray_key {
                        let (slot, place) = (*slot, *place);
                        self.begin_tray_drag(n, slot, place, key, x, y);
                        return;
                    }
                }
                if far > START_DRAG {
                    if let Some(source) = start.clone() {
                        let (slot, place) = (*slot, *place);
                        self.hide_tip();
                        self.feel(n, slot, place, None);
                        self.grab = Grab::Start;
                        self.point(n, None);
                        self.begin_start_drag(n, x, y, source);
                        return;
                    }
                }
                match (slot, drag.clone()) {
                    (Slot::Bar(Island::Apps), Some(key)) if far > APP_DRAG => {
                        let place = *place;
                        self.hide_tip();
                        self.feel(n, Slot::Bar(Island::Apps), place, None);
                        self.grab = Grab::App(key, h);
                        self.drag_app(n, x);
                    }
                    (Slot::Bar(i), None) if far > ISLAND_DRAG && *i != Island::Pill && self.shown.panel.is_none() => {
                        let i = *i;
                        let place = *place;
                        self.hide_tip();
                        self.squeeze(n, Slot::Bar(i), false);
                        self.feel(n, Slot::Bar(i), place, None);
                        self.grab = Grab::Island(i);
                        self.drag_island(n, i, x);
                    }
                    (Slot::Pop, None) if far > WINDOW_DRAG && matches!(self.panel(), Some(What::Windows(_))) => {
                        let (place, px, py) = (*place, *px, *py);
                        let Some((Act::Window(win), r)) = self.screens[n].spot(Slot::Pop, place).map(|(s, r)| (s.act.clone(), r)) else { return };
                        let home = self.screens[n].nest(&self.st).unwrap_or_default();
                        self.feel(n, Slot::Pop, place, None);
                        self.close(false);
                        self.point(n, None);
                        // An earlier press does not count.
                        util::pressed(VK_ESCAPE);
                        self.grab = Grab::Window;
                        self.shown.cargo = Some(Cargo { win, at: self.last, grip: (px - r.x, py - r.y), home, to: None });
                        self.haul();
                    }
                    _ => {}
                }
            }
            Grab::Slide(s, r, thick) => {
                let (s, r, thick) = (s.clone(), *r, *thick);
                self.slide(&s, r, thick, x);
            }
            Grab::Text(f, slot) => {
                let (f, slot) = (*f, *slot);
                self.place_caret(n, slot, f, x, true);
            }
            Grab::App(..) => self.drag_app(n, x),
            Grab::Start => self.move_start_drag(n, x, y),
            Grab::Island(i) => {
                let i = *i;
                self.drag_island(n, i, x);
            }
            Grab::Tray(_) => self.move_tray_drag(n, x, y),
            Grab::Window => {}
        }
    }

    /// The window on the pointer follows it, and where it would go is marked.
    pub fn haul(&mut self) {
        let Some(mut c) = self.shown.cargo else { return };
        // The keyboard belongs to another program, so nobody tells us about its keys.
        self.later(Tick::Haul, 60);
        if util::pressed(VK_ESCAPE) || !wins::exists(c.win) {
            win::capture(None);
            return self.let_go();
        }
        c.at = self.last;
        let (x, y) = c.at;
        let glass = |s: &crate::overlay::Overlay| {
            let (x, y) = s.point(x - s.m.x, y - s.m.y);
            s.hit(&self.st, x, y).is_some()
        };
        let back = c.home.contains(x as f32, y as f32) || self.screens.iter().any(glass);
        c.to = if back { None } else { wins::landing(c.win, x, y) };
        self.shown.cargo = Some(c);
        if self.dirty == 0 {
            // Nothing else has changed, so there is no need to look at everything.
            self.aside();
            for s in &mut self.screens {
                if s.haul(&self.st, self.motion, Some(&c), 0).is_err() {
                    self.dirty |= topic::VIEW;
                }
            }
        }
    }
    fn drop_window(&mut self) {
        self.dirty |= topic::VIEW;
        let Some((win, to)) = self.shown.cargo.take().and_then(|c| Some((c.win, c.to?))) else { return };
        if wins::move_to(win, &to) {
            if !self.run.hands_off {
                wins::front(win);
            }
            self.after(Tick::Windows, 200);
        } else {
            self.say(tr("This window stays where it is"), tr("It runs as administrator, so Windows does not let others move it."));
        }
    }

    /// The pointer is at a point of screen `n`, or has left it.
    pub fn point(&mut self, n: usize, at: Option<(f32, f32)>) {
        let win = self.screens[n].input;
        let hit = at.and_then(|(x, y)| self.screens[n].hit(&self.st, x, y)).filter(|(s, _)| self.shown.menu.is_none() || *s == Slot::Menu).map(|(s, p)| (win, s, p));
        self.pointer = at.map(|(x, y)| (win, x, y));
        let over_apps = matches!(hit, Some((_, Slot::Bar(Island::Apps), _)));
        if hit == self.hover {
            if let (true, Some((x, _))) = (over_apps, at) {
                self.screens[n].lens_to(x);
            }
            return;
        }
        let was = std::mem::replace(&mut self.hover, hit);
        // Another surface than before: that one loses its highlight.
        if let Some((w, slot, _)) = was.filter(|w| hit.is_none_or(|h| (h.0, h.1) != (w.0, w.1))) {
            if let Some(k) = self.index(w) {
                let _ = self.screens[k].with(&self.st, self.motion, slot, |cx, s| s.page.hover(cx, None));
                if let Slot::Bar(i) = slot {
                    self.screens[k].lift(&self.st, i, false, self.motion);
                }
                if slot == Slot::Bar(Island::Apps) {
                    self.screens[k].magnify(None, self.motion);
                }
            }
        }
        if let Some((_, slot, place)) = hit {
            let _ = self.screens[n].with(&self.st, self.motion, slot, |cx, s| s.page.hover(cx, place));
            if let (Slot::Bar(i), true) = (slot, was.is_none_or(|w| (w.0, w.1) != (win, slot))) {
                self.screens[n].lift(&self.st, i, true, self.motion);
            }
            if over_apps && !matches!(was, Some((w, Slot::Bar(Island::Apps), _)) if w == win) {
                self.screens[n].magnify(at.map(|a| a.0), self.motion);
            }
        }
        let spot = hit.and_then(|(_, s, p)| self.screens[n].spot(s, p?)).map(|(s, _)| s.clone());
        win::text_cursor(spot.as_ref().is_some_and(|s| s.role == Role::Field));
        // Pointing chooses in the switcher only after the cursor has moved.
        if let (Some(What::Switcher), Some(Act::Window(w))) = (self.panel(), spot.as_ref().map(|s| &s.act)) {
            if self.switch_cursor.is_none() {
                if let Some(i) = self.st.switch.iter().position(|x| x == w).filter(|i| *i != self.st.selected) {
                    self.st.selected = i;
                    self.dirty |= topic::VIEW;
                }
            }
        }
        self.previews(hit, spot.map(|s| (s.act, s.tip)));
    }

    /// Tooltips, and pictures of an app's windows when pointing at it.
    fn previews(&mut self, hit: Option<(isize, Slot, Option<Place>)>, spot: Option<(Act, Option<String>)>) {
        self.hide_tip();
        // Whoever has just called the bar is still looking for something, not pointing at it.
        let calling = self.revealed.is_some() && self.screens.iter().any(|s| self.at_edge(s));
        let rest = if calling { 1000 } else { 450 };
        let windows = match &spot {
            Some((Act::App(id), _)) if matches!(hit, Some((_, Slot::Bar(_), _))) => self.st.tasks.iter().find(|t| t.id == *id).filter(|t| !t.windows.is_empty()).map(|t| t.id.clone()),
            _ => None,
        };
        if self.soft {
            let over_it = matches!(hit, Some((_, s, _)) if s == Slot::Pop || matches!(s, Slot::Bar(i) if self.panel().and_then(crate::overlay::panel_owner) == Some(i)));
            match (&windows, self.panel()) {
                (Some(a), Some(What::Windows(b))) if a == b => self.cancel(Tick::Unhover),
                // From one app to the next without waiting.
                (Some(_), Some(What::Windows(_))) => {
                    self.cancel(Tick::Unhover);
                    self.after(Tick::Tip, 60);
                }
                _ if over_it => self.cancel(Tick::Unhover),
                _ => self.after(Tick::Unhover, 260),
            }
            if windows.is_none() && spot.as_ref().is_some_and(|s| s.1.is_some()) {
                self.after(Tick::Tip, rest);
            }
        } else if self.shown.panel.is_none() && matches!(spot, Some((Act::Open(What::Shot), _))) {
            // Long enough for a pointer that only passes by.
            self.after(Tick::Tip, 140);
        } else if windows.is_some() && self.shown.panel.is_none() || windows.is_none() && spot.is_some_and(|s| s.1.is_some()) {
            self.after(Tick::Tip, rest);
        }
    }
    fn hide_tip(&mut self) {
        self.cancel(Tick::Tip);
        if self.shown.tip.take().is_some() {
            self.dirty |= topic::VIEW;
        }
    }
    /// The pointer has rested on something long enough.
    pub fn show_tip(&mut self) {
        let Some((win, slot, Some(place))) = self.hover else { return };
        let Some(n) = self.index(win) else { return };
        if !matches!(self.grab, Grab::None) || self.shown.menu.is_some() {
            return;
        }
        let Some((s, r)) = self.screens[n].spot(slot, place).map(|(s, r)| (s.clone(), r)) else { return };
        let mon = self.screens[n].m.id;
        if let (Act::App(id), Slot::Bar(_)) = (&s.act, slot) {
            if self.st.tasks.iter().any(|t| t.id == *id && !t.windows.is_empty()) {
                if self.soft || self.shown.panel.is_none() {
                    self.open_soft(What::Windows(id.clone()), mon, r);
                }
                return;
            }
        }
        if matches!(s.act, Act::Open(What::Shot)) && self.shown.panel.is_none() {
            return self.open_soft(What::Shot, mon, r);
        }
        if let Some(t) = s.tip.filter(|t| !t.is_empty()) {
            if self.soft {
                self.close(false);
            }
            self.shown.tip = Some(Panel { what: What::Tip(t), monitor: mon, from: r });
            self.dirty |= topic::VIEW;
        }
    }

    fn press(&mut self, h: isize, button: Button, sx: i32, sy: i32) {
        let Some(n) = self.index(h) else { return };
        // A second button during a tray reorder must not open menus or start anything else.
        if matches!(self.grab, Grab::Tray(_)) {
            return;
        }
        if matches!(self.grab, Grab::Window) {
            // Any other button means "never mind".
            win::capture(None);
            return self.let_go();
        }
        let (x, y) = self.screens[n].desktop_point(sx, sy);
        self.point(n, Some((x, y)));
        self.hide_tip();
        self.show_focus(None);
        let hit = self.screens[n].hit(&self.st, x, y);
        if self.shown.menu.is_some() && !matches!(hit, Some((Slot::Menu, _))) {
            self.close_menu();
            // The menu was in the way of whatever is under it: this click only closed it.
            return;
        }
        let Some((slot, place)) = hit else { return };
        let Some((spot, r)) = place.and_then(|p| self.screens[n].spot(slot, p)).map(|(s, r)| (s.clone(), r)) else {
            // On an empty part of the bar the right button still means the bar's menu.
            if self.is_island(n, slot) && button == Button::Right {
                self.open_menu(What::Menu(Menu::Bar), self.screens[n].m.id, x, y);
            } else {
                self.set_field(self.home_field());
            }
            return;
        };
        let place = place.unwrap();
        // A tray right-click hands focus over on release, after the click is confirmed.
        if button != Button::Right || !matches!(spot.alt, Act::TrayMenu(_)) {
            self.resume_tray_input(h);
        }
        // Using a panel that opened by itself makes it stay, and gives it the keyboard.
        if self.soft && button == Button::Left && matches!(spot.act, Act::Field(_)) {
            self.keep_open(h);
        }
        // Back from another window to one of ours that stayed open.
        if slot == Slot::Sheet && matches!(self.panel(), Some(What::Settings(_) | What::Welcome(_))) && wins::foreground() != h {
            self.keep_open(h);
        }
        win::capture(Some(h));
        // A double-click on an open folder's title selects the whole name, ready to replace.
        let folder_title = matches!(&spot.act, Act::Field(Field::FolderName)) && button == Button::Left;
        let double_title = if folder_title {
            let now = Instant::now();
            let again = self.last_folder_click.is_some_and(|(then, px, py)| now.saturating_duration_since(then) <= smooth_platform::tray::double_click_time() && (x - px).hypot(y - py) <= 12.0);
            self.last_folder_click = (!again).then_some((now, x, y));
            again
        } else {
            self.last_folder_click = None;
            false
        };
        self.grab = match (&spot.act, button) {
            (Act::Slide(s), Button::Left) => {
                let thick = spot.r.h > 26.0;
                self.slide(s, r, thick, x);
                Grab::Slide(s.clone(), r, thick)
            }
            (Act::Field(f), Button::Left) => {
                self.set_field(Some(*f));
                if double_title {
                    if let Some(t) = self.st.drafts.get_mut(f) {
                        t.select_all();
                    }
                    // Keep the selection stable: a tiny move of the held mouse must not
                    // collapse it back to a caret. The next click places the caret again.
                    self.dirty |= topic::EDIT | topic::VIEW;
                    Grab::None
                } else {
                    self.place_caret(n, slot, *f, x, win::held(VK_SHIFT));
                    Grab::Text(*f, slot)
                }
            }
            _ => {
                if button == Button::Left && matches!(slot, Slot::Bar(_)) {
                    self.squeeze(n, slot, true);
                }
                self.feel(n, slot, place, Some((x, y)));
                Grab::Press { win: h, slot, place, label: spot.label.clone(), button, x, y, drag: spot.drag.clone(), start: spot.start.clone(), take: spot.take }
            }
        };
    }
    /// What was pressed gives way and lights up at that point; `None` when it is let go.
    fn feel(&mut self, n: usize, slot: Slot, place: Place, at: Option<(f32, f32)>) {
        let _ = self.screens[n].with(&self.st, self.motion, slot, |cx, s| {
            s.page.press(cx, place, at.map(|(x, y)| (x - s.rect.x, y - s.rect.y)))?;
            match s.page.spot(place).and_then(|p| p.pic.as_ref()) {
                Some(key) => s.page.poke(cx, key, if at.is_some() { Poke::Down } else { Poke::Up }),
                None => Ok(()),
            }
        });
    }
    /// A panel that has grown out of an island takes its place, but is not the bar.
    fn is_island(&self, n: usize, slot: Slot) -> bool {
        matches!(slot, Slot::Bar(_)) && matches!(self.screens[n].surface(slot).map(|s| &s.what), Some(What::Island(_)))
    }
    /// The glass gives way a little under the finger.
    fn squeeze(&mut self, n: usize, slot: Slot, down: bool) {
        let on = if down { self.motion.feedback() } else { self.motion.bounce() };
        let island = matches!(self.screens[n].surface(slot).map(|s| &s.what), Some(What::Island(i)) if *i != Island::Apps);
        // Letting go always counts, whatever the island has become since.
        if !down || island && !self.motion.reduced {
            let _ = self.screens[n].with(&self.st, self.motion, slot, |_, s| s.glass.press(down, on));
        }
    }

    fn release(&mut self, h: isize, button: Button, sx: i32, sy: i32) {
        let Some(n) = self.index(h) else { return };
        if matches!(self.grab, Grab::Tray(_)) && button != Button::Left {
            return;
        }
        if matches!(self.grab, Grab::Window) {
            self.moved(h, sx, sy);
        }
        let (x, y) = self.screens[n].desktop_point(sx, sy);
        let monitor = self.screens[n].m.id;
        let grab = std::mem::replace(&mut self.grab, Grab::None);
        win::capture(None);
        match grab {
            Grab::Press { win, slot, place, label, button: b, .. } if win == h && b == button => {
                self.squeeze(n, slot, false);
                self.feel(n, slot, place, None);
                let hit = self.screens[n].hit(&self.st, x, y);
                let Some((spot, from)) = self.screens[n].spot(slot, place).map(|(s, r)| (s.clone(), r)) else { return };
                // The page may have changed in the meantime; then this is a different button.
                if hit != Some((slot, Some(place))) || spot.label != label {
                    return;
                }
                let at = At { monitor, slot, from, x, y };
                match button {
                    Button::Left => self.act(spot.act, at),
                    Button::Right => {
                        // The menu is about this one, so the card next to the results should be too.
                        if let Act::Result(i) = spot.act {
                            self.st.selected = i;
                            self.dirty |= topic::SEARCH;
                        }
                        let act = match (&spot.alt, slot) {
                            (Act::None, _) if self.is_island(n, slot) => Act::Open(What::Menu(Menu::Bar)),
                            (Act::TrayMenu(i), _) if win::held(VK_SHIFT) => {
                                let Some(icon) = self.st.tray.get(*i) else { return };
                                let pid = smooth_platform::tray::owner_pid(icon);
                                let end = (pid != 0 && !wins::is_shell(pid)).then_some(pid);
                                Act::Open(What::Menu(Menu::Tray(end, icon.pin_key.clone())))
                            }
                            _ => spot.alt,
                        };
                        self.act(act, at);
                    }
                    Button::Middle => match spot.act {
                        Act::App(id) if slot == Slot::Bar(Island::Apps) && self.st.cfg.bar.middle_click_closes => self.act(Act::CloseApp(id), at),
                        Act::App(id) => self.act(Act::NewWindow(id), at),
                        Act::Window(w) => self.act(Act::CloseWindow(w), at),
                        _ => {}
                    },
                }
            }
            Grab::Press { slot, place, .. } => {
                self.squeeze(n, slot, false);
                self.feel(n, slot, place, None);
            }
            Grab::Slide(s, ..) => self.slide_end(&s),
            Grab::App(id, _) => self.drop_app(n, &id),
            Grab::Island(..) => {
                self.shown.held = None;
                self.dirty |= topic::VIEW;
            }
            Grab::Start => self.finish_start_drag(n, x, y),
            Grab::Tray(ctx) => self.finish_tray_drag(n, ctx, x, y),
            Grab::Window => self.drop_window(),
            _ => {}
        }
        // What was pressed may have taken the bar off this screen.
        if let Some(n) = self.screens.iter().position(|s| s.m.id == monitor) {
            self.point(n, Some((x, y)));
        }
    }
    /// The button was released where we could not see it.
    pub fn let_go(&mut self) {
        match std::mem::replace(&mut self.grab, Grab::None) {
            Grab::None => {}
            Grab::Press { win, slot, place, .. } => {
                if let Some(n) = self.index(win) {
                    self.squeeze(n, slot, false);
                    self.feel(n, slot, place, None);
                }
            }
            Grab::Slide(s, ..) => self.slide_end(&s),
            Grab::App(id, win) => {
                if let Some(n) = self.index(win) {
                    self.drop_app(n, &id);
                }
            }
            Grab::Island(..) => {
                self.shown.held = None;
                self.dirty |= topic::VIEW;
            }
            Grab::Start => self.cancel_start_drag(),
            Grab::Tray(ctx) => {
                self.cancel_tray_drag();
                self.restore_tray_focus(ctx.n, ctx.restore);
            }
            Grab::Window => {
                self.shown.cargo = None;
                self.dirty |= topic::VIEW;
            }
            Grab::Text(..) => {}
        }
    }

    fn slide(&mut self, s: &Slide, r: Rect, thick: bool, x: f32) {
        let v = if thick { (x - r.x - r.h / 2.0) / (r.w - r.h) } else { (x - r.x) / r.w };
        self.slide_to(s, v.clamp(0.0, 1.0));
    }
    pub fn slide_to(&mut self, s: &Slide, v: f32) {
        match s {
            Slide::Volume => {
                if self.st.sound.muted && v > 0.0 {
                    let _ = self.to.audio.send(audio::Cmd::ToggleMute);
                }
                (self.st.sound.volume, self.st.sound.muted) = (v, false);
                let _ = self.to.audio.send(audio::Cmd::Volume(v));
                self.dirty |= topic::SOUND;
            }
            Slide::App(exe) => {
                for x in self.st.sound.sessions.iter_mut().filter(|x| x.exe == *exe) {
                    x.volume = v;
                }
                let _ = self.to.audio.send(audio::Cmd::Session(exe.clone(), v));
                self.dirty |= topic::SOUND;
            }
            Slide::Brightness(m) => {
                for x in self.st.screens.iter_mut().filter(|x| x.monitor == *m) {
                    x.level = v;
                }
                let _ = self.to.light.send(smooth_platform::power::Cmd::Set(*m, v));
                self.dirty |= topic::SOUND;
            }
            Slide::Seek => {
                if let Some(t) = &mut self.st.track {
                    (t.position, t.at) = (t.duration * v as f64, Instant::now());
                    self.dirty |= topic::MEDIA;
                }
            }
            Slide::Tint => self.set(|c| c.look.tint = 0.3 + 0.65 * v),
            Slide::IconSize => self.set(|c| c.bar.icon_size = (Bar::ICON_SIZE_MIN + (Bar::ICON_SIZE_MAX - Bar::ICON_SIZE_MIN) * v).round()),
            Slide::StartRows => {
                let lo = smooth_core::config::SearchCfg::START_ROWS_MIN as f32;
                let hi = smooth_core::config::SearchCfg::START_ROWS_MAX as f32;
                self.set(|c| c.search.start_rows = (lo + (hi - lo) * v).round().clamp(lo, hi) as u8);
            }
        }
    }
    fn slide_end(&mut self, s: &Slide) {
        // A song is moved once, when the finger lifts.
        if let (Slide::Seek, Some(t)) = (s, &self.st.track) {
            let _ = self.to.media.send(smooth_platform::media::Cmd::Seek(t.position));
        }
    }

    fn drag_app(&mut self, n: usize, x: f32) {
        let Grab::App(id, _) = &self.grab else { return };
        let id = id.clone();
        let scale = self.screens[n].scale;
        let _ = self.screens[n].with(&self.st, self.motion, Slot::Bar(Island::Apps), |_, s| {
            s.page.held = Some(id.clone());
            s.page.carry(&id, x - s.rect.x, scale)
        });
        // The others make room.
        let Some(s) = self.screens[n].surface(Slot::Bar(Island::Apps)) else { return };
        let centres: Vec<(String, f32)> = s.page.out.spots.iter().filter_map(|p| Some((p.drag.clone()?, p.r.cx() + s.rect.x))).collect();
        let Some(from) = centres.iter().position(|c| c.0 == id) else { return };
        let to = drop_index(&centres.iter().map(|c| c.1).collect::<Vec<_>>(), from, x);
        if to != from {
            let place = |st: &State, k: &str| st.order.iter().position(|o| o == k);
            if let (Some(a), Some(b)) = (place(&self.st, &id), place(&self.st, &centres[to].0)) {
                move_item(&mut self.st.order, a, b);
                self.windows();
            }
        }
    }
    fn drop_app(&mut self, n: usize, _id: &str) {
        let _ = self.screens[n].with(&self.st, self.motion, Slot::Bar(Island::Apps), |_, s| s.page.held = None);
        self.dirty |= topic::APPS;
        let pins: Vec<String> = self.st.order.iter().filter(|o| self.st.pins().contains(o)).cloned().collect();
        if pins != self.st.pins() {
            self.set(|c| c.bar.pins = Some(pins));
        }
    }
    // Tray icon order and its local animation.

    /// Keeps the saved background order in step with newly seen tray icons: new icons
    /// join the end, absent ones keep their place, and pinned icons are not listed there.
    pub(crate) fn sync_tray_orders(&mut self) {
        let pins = self.st.cfg.bar.tray_pins.clone();
        let mut order = self.st.cfg.bar.tray_order.clone();
        let mut seen: std::collections::HashSet<String> = order.iter().cloned().collect();
        let mut changed = false;
        for t in &self.st.tray {
            if !t.available() || t.pin_key.is_empty() || pins.contains(&t.pin_key) {
                continue;
            }
            if seen.insert(t.pin_key.clone()) {
                order.push(t.pin_key.clone());
                changed = true;
            }
        }
        let before = order.len();
        order.retain(|k| !pins.contains(k));
        if order.len() != before {
            changed = true;
        }
        if changed || order != self.st.cfg.bar.tray_order {
            self.set(|c| c.bar.tray_order = order);
        }
    }

    pub(crate) fn tray_anim_fast_timer(&mut self, on: bool) {
        if self.tray_anim_fast == on {
            return;
        }
        self.tray_anim_fast = on;
        unsafe {
            if on {
                let _ = windows::Win32::Media::timeBeginPeriod(1);
            } else {
                let _ = windows::Win32::Media::timeEndPeriod(1);
            }
        }
    }

    pub(crate) fn wake_tray_anim(&mut self, moving: bool) {
        if moving {
            self.tray_anim_fast_timer(true);
            self.after(Tick::TrayAnim, 8);
        } else {
            self.tray_anim_fast_timer(false);
            self.cancel(Tick::TrayAnim);
        }
    }

    pub(crate) fn tray_anim_tick(&mut self) {
        self.dirty |= topic::TRAY | topic::ICONS | topic::VIEW;
    }

    /// Updates both tray animation maps from the current saved/preview orders.
    pub(crate) fn sync_tray_anims(&mut self) -> bool {
        if self.st.tray.is_empty() && self.st.tray_pin_anim.is_empty() && self.st.tray_bg_anim.is_empty() && self.st.tray_drag.is_none() {
            return false;
        }
        let now = Instant::now();
        let spring = self.motion.follow();
        let pins = self.st.tray_pinned();
        let mut pin_targets: Vec<(String, Rect)> = if pins.is_empty() {
            Vec::new()
        } else {
            bar::status_pin_slots(&self.st, &self.gfx.shared, pins.len())
                .into_iter()
                .zip(pins.into_iter())
                .map(|(slot, (_, key))| (key, slot))
                .collect()
        };
        let bg = self.st.tray_background();
        let qctx = self
            .screens
            .iter()
            .find(|s| self.shown.panel.as_ref().is_some_and(|p| p.monitor == s.m.id && matches!(p.what, What::Quick(Quick::Main))))
            .map(|s| s.ctx)
            .or_else(|| self.screens.first().map(|s| s.ctx));
        let mut bg_targets: Vec<(String, Rect)> = match qctx {
            Some(ctx) if !bg.is_empty() => quick::tray_grid_slots(&self.st, ctx, bg.len()).into_iter().zip(bg.into_iter()).map(|(slot, (_, key))| (key, slot)).collect(),
            _ => Vec::new(),
        };
        let drag = self.st.tray_drag.as_ref().map(|d| (d.zone, d.key.clone(), d.pointer, d.offset));
        let mut place_moving = false;
        if let Some((zone, ref key, pointer, offset)) = drag {
            let (targets, base) = match zone {
                TrayZone::Pinned => (&mut pin_targets as &mut Vec<(String, Rect)>, 32.0),
                TrayZone::Background => (&mut bg_targets as &mut Vec<(String, Rect)>, 38.0),
            };
            if let Some(slot) = targets.iter().find(|(k, _)| k == key).map(|(_, r)| *r) {
                if let Some(d) = self.st.tray_drag.as_mut() {
                    d.place.move_to(now, slot, spring);
                    place_moving = !d.place.settled(now);
                }
            }
            if let Some(t) = targets.iter_mut().find(|(k, _)| k == key) {
                t.1 = rect(pointer.0 - offset.0 - base / 2.0, pointer.1 - offset.1 - base / 2.0, base, base);
            }
        }
        let pin_snap = drag.as_ref().filter(|(z, ..)| *z == TrayZone::Pinned).map(|(_, k, ..)| k.clone());
        let bg_snap = drag.as_ref().filter(|(z, ..)| *z == TrayZone::Background).map(|(_, k, ..)| k.clone());
        let mut moving = place_moving;
        moving |= sync_tray_map(&mut self.st.tray_pin_anim, &pin_targets, pin_snap.as_deref(), now, spring);
        moving |= sync_tray_map(&mut self.st.tray_bg_anim, &bg_targets, bg_snap.as_deref(), now, spring);
        if !pin_targets.is_empty() || !bg_targets.is_empty() || drag.is_some() {
            self.dirty |= topic::TRAY | topic::ICONS;
        }
        moving
    }

    fn tray_drag_geometry(&self, n: usize, zone: TrayZone) -> (Vec<String>, Vec<Rect>) {
        match zone {
            TrayZone::Pinned => {
                let keys: Vec<String> = self.st.tray_pinned().into_iter().map(|(_, k)| k).collect();
                let slots = bar::status_pin_slots(&self.st, &self.gfx.shared, keys.len());
                (keys, slots)
            }
            TrayZone::Background => {
                let keys: Vec<String> = self.st.tray_background().into_iter().map(|(_, k)| k).collect();
                let slots = self.screens.get(n).map(|s| quick::tray_grid_slots(&self.st, s.ctx, keys.len())).unwrap_or_default();
                (keys, slots)
            }
        }
    }

    fn begin_tray_drag(&mut self, n: usize, slot: Slot, place: Place, key: String, x: f32, y: f32) {
        let zone = if self.st.cfg.bar.tray_pins.iter().any(|k| *k == key) { TrayZone::Pinned } else { TrayZone::Background };
        let Some(rect) = self.screens.get(n).and_then(|s| s.surface(slot)).map(|s| s.rect) else { return };
        let local = (x - rect.x, y - rect.y);
        let (keys, slots) = self.tray_drag_geometry(n, zone);
        let Some(at) = keys.iter().position(|k| *k == key) else { return };
        let slot_rect = slots[at];
        let offset = (local.0 - slot_rect.cx(), local.1 - slot_rect.cy());
        let mut full = if zone == TrayZone::Pinned { self.st.cfg.bar.tray_pins.clone() } else { self.st.cfg.bar.tray_order.clone() };
        if !full.iter().any(|k| k == &key) {
            full.push(key.clone());
        }
        self.hide_tip();
        self.squeeze(n, slot, false);
        self.feel(n, slot, place, None);
        self.point(n, None);
        // A bar drag must hear Escape even while another app was in front.
        let input = self.screens[n].input;
        let front = wins::foreground();
        let restore = if front != 0 && front != input && !self.screens.iter().any(|s| s.input == front) { front } else { 0 };
        if restore != 0 {
            win::focus(input);
        }
        self.st.tray_drag = Some(TrayDrag { zone, key: key.clone(), pointer: local, offset, over: true, order: full, place: StartAnim::new(slot_rect) });
        self.grab = Grab::Tray(TrayDragGrab { n, slot, zone, key, restore });
        self.dirty |= topic::TRAY | topic::ICONS | topic::VIEW;
    }

    fn restore_tray_focus(&self, n: usize, restore: isize) {
        if restore != 0 && self.screens.get(n).is_some_and(|s| wins::foreground() == s.input) && wins::exists(restore) {
            win::focus(restore);
        }
    }

    fn move_tray_drag(&mut self, n: usize, x: f32, y: f32) {
        let (sn, slot, zone, key) = match &self.grab {
            Grab::Tray(ctx) => (ctx.n, ctx.slot, ctx.zone, ctx.key.clone()),
            _ => return,
        };
        if sn != n {
            if let Some(d) = self.st.tray_drag.as_mut() {
                d.over = false;
            }
            self.dirty |= topic::TRAY | topic::ICONS | topic::VIEW;
            return;
        }
        let Some(rect) = self.screens.get(n).and_then(|s| s.surface(slot)).map(|s| s.rect) else { return };
        let local = (x - rect.x, y - rect.y);
        let (keys, slots) = self.tray_drag_geometry(n, zone);
        let inside = tray_slots_bounds(&slots).is_some_and(|b| tray_point_inside(b, local));
        if let Some(drag) = self.st.tray_drag.as_mut() {
            drag.pointer = local;
            drag.over = inside;
            if inside && !keys.is_empty() {
                let gap = if zone == TrayZone::Pinned {
                    slots.iter().filter(|r| r.cx() < local.0).count()
                } else {
                    tray_grid_gap(&slots, local)
                };
                if let Some(next) = tray_order_with_gap(&drag.order, &keys, &key, gap) {
                    drag.order = next;
                }
            }
        }
        self.dirty |= topic::TRAY | topic::ICONS | topic::VIEW;
    }

    fn finish_tray_drag(&mut self, n: usize, ctx: TrayDragGrab, x: f32, y: f32) {
        let Some(drag) = self.st.tray_drag.take() else {
            self.restore_tray_focus(ctx.n, ctx.restore);
            return;
        };
        let mut commit = false;
        if ctx.n == n {
            if let Some(rect) = self.screens.get(n).and_then(|s| s.surface(ctx.slot)).map(|s| s.rect) {
                let local = (x - rect.x, y - rect.y);
                let (_, slots) = self.tray_drag_geometry(n, ctx.zone);
                commit = tray_slots_bounds(&slots).is_some_and(|b| tray_point_inside(b, local));
            }
        }
        if commit {
            let mut order = drag.order;
            let current = match ctx.zone {
                TrayZone::Pinned => self.st.cfg.bar.tray_pins.clone(),
                TrayZone::Background => self.st.cfg.bar.tray_order.clone(),
            };
            for key in current {
                if !order.contains(&key) {
                    order.push(key);
                }
            }
            match ctx.zone {
                TrayZone::Pinned => self.set(|c| c.bar.tray_pins = order),
                TrayZone::Background => self.set(|c| c.bar.tray_order = order),
            }
        } else {
            self.dirty |= topic::TRAY | topic::ICONS | topic::VIEW;
        }
        self.restore_tray_focus(ctx.n, ctx.restore);
    }

    pub(crate) fn cancel_tray_drag(&mut self) {
        if matches!(self.grab, Grab::Tray(_)) {
            self.grab = Grab::None;
            win::capture(None);
        }
        if self.st.tray_drag.take().is_some() {
            self.dirty |= topic::TRAY | topic::ICONS | topic::VIEW;
        }
    }

    fn drag_island(&mut self, n: usize, i: Island, x: f32) {
        self.shown.held = Some((i, x));
        self.dirty |= topic::VIEW;
        // The first island to the right of the pointer comes after it.
        let next = self.screens[n].bar.iter().filter(|b| b.0 != i && b.1.rect.cx() > x).min_by(|a, b| a.1.rect.x.total_cmp(&b.1.rect.x)).map(|b| b.0);
        let mut order = self.st.cfg.bar.order.clone();
        order.retain(|o| *o != i);
        let at = next.and_then(|k| order.iter().position(|o| *o == k)).unwrap_or(order.len());
        order.insert(at, i);
        if order != self.st.cfg.bar.order {
            self.set(|c| c.bar.order = order);
        }
    }

    fn wheel(&mut self, h: isize, delta: i32, sx: i32, sy: i32) {
        let Some(n) = self.index(h) else { return };
        let (x, y) = self.screens[n].desktop_point(sx, sy);
        let Some((slot, _)) = self.screens[n].hit(&self.st, x, y) else { return };
        let bar = matches!(self.screens[n].surface(slot).map(|s| &s.what), Some(What::Island(Island::Pill | Island::Status)));
        if bar {
            // Fine wheels send many small steps.
            self.turned += delta;
            let steps = self.turned / 60;
            if steps != 0 {
                self.turned -= steps * 60;
                self.volume(steps);
            }
            return;
        }
        let _ = self.screens[n].with(&self.st, self.motion, slot, |cx, s| {
            let what = s.what.clone();
            s.page.scroll(cx, &what, -delta as f32 / 120.0 * NOTCH)
        });
        self.hover = None;
        self.point(n, Some((x, y)));
        self.point_clip();
    }
    /// Louder or quieter, and show how much.
    pub fn volume(&mut self, steps: i32) {
        let _ = self.to.audio.send(audio::Cmd::Step(steps));
        self.st.sound.volume = (self.st.sound.volume + steps as f32 / 100.0).clamp(0.0, 1.0);
        if steps > 0 {
            self.st.sound.muted = false;
        }
        self.volume_shown();
    }
    pub fn volume_shown(&mut self) {
        self.st.volume_until = Some(Instant::now() + Duration::from_millis(1500));
        self.dirty |= topic::SOUND | topic::PILL;
    }

    // Text.

    /// The field that has the caret when nothing else does.
    fn home_field(&self) -> Option<Field> {
        match self.panel()? {
            What::Start => Some(Field::Search),
            What::Clips => Some(Field::Clips),
            _ => None,
        }
    }
    fn composing(&self) -> bool {
        self.st.field.and_then(|f| self.st.drafts.get(&f)).is_some_and(TextBox::composing)
    }
    fn cancel_ime(&mut self) {
        if let Some(f) = self.st.field {
            if let Some(t) = self.st.drafts.get_mut(&f) {
                if t.preedit.take().is_some() {
                    self.dirty |= topic::EDIT;
                }
            }
        }
        if let Some((n, _)) = self.front() {
            win::cancel_ime(self.screens[n].input);
        }
    }
    pub fn set_field(&mut self, f: Option<Field>) {
        if self.st.field == f {
            return;
        }
        self.cancel_ime();
        self.commit_field();
        let was_folder = self.st.field == Some(Field::FolderName);
        self.st.field = f;
        if let Some(f) = f {
            self.st.drafts.entry(f).or_default();
        }
        if was_folder || f == Some(Field::FolderName) {
            self.dirty |= topic::VIEW;
        }
        if f == Some(Field::FolderName) {
            self.show_folder_edit_anim();
        } else if was_folder {
            self.retract_folder_edit_anim();
        }
        self.dirty |= topic::EDIT;
    }

    /// Keeps the system timer fine-grained while the rename controls move, so their
    /// frames land evenly instead of on the coarse ~15.6 ms scheduler tick.
    pub(crate) fn folder_edit_fast_timer(&mut self, on: bool) {
        if self.folder_edit_fast == on {
            return;
        }
        self.folder_edit_fast = on;
        unsafe {
            if on {
                let _ = windows::Win32::Media::timeBeginPeriod(1);
            } else {
                let _ = windows::Win32::Media::timeEndPeriod(1);
            }
        }
    }

    fn schedule_folder_edit_frame(&mut self) {
        self.folder_edit_fast_timer(true);
        self.after(Tick::FolderEdit, 8);
    }

    /// The folder name's confirm/cancel controls slide out of the field and fade in.
    pub(crate) fn show_folder_edit_anim(&mut self) {
        let now = Instant::now();
        let spring = self.motion.retreat();
        self.st.folder_edit_anim.go(now, 1.0, spring);
        if self.st.folder_edit_anim.settled(now) {
            self.folder_edit_fast_timer(false);
        } else {
            self.schedule_folder_edit_frame();
        }
        self.dirty |= topic::VIEW;
    }

    /// The controls slide back into the field and fade out, also after the field lost focus.
    pub(crate) fn retract_folder_edit_anim(&mut self) {
        let now = Instant::now();
        let spring = self.motion.retreat();
        self.st.folder_edit_anim.go(now, 0.0, spring);
        if self.st.folder_edit_anim.settled(now) {
            self.cancel(Tick::FolderEdit);
            self.folder_edit_fast_timer(false);
        } else {
            self.schedule_folder_edit_frame();
        }
        self.dirty |= topic::VIEW;
    }

    /// Forget the folder name controls at once (the folder or panel is going away).
    pub(crate) fn clear_folder_edit_anim(&mut self) {
        self.st.folder_edit_anim.set(0.0);
        self.cancel(Tick::FolderEdit);
        self.folder_edit_fast_timer(false);
        self.dirty |= topic::VIEW;
    }

    /// Repaints the folder name's confirm/cancel buttons while they slide in or back.
    pub(crate) fn folder_edit_tick(&mut self) {
        let now = Instant::now();
        let spring = self.motion.retreat();
        let editing = self.st.field == Some(Field::FolderName);
        let target = self.st.folder_edit_anim.target();
        if editing && target < 0.5 {
            self.st.folder_edit_anim.go(now, 1.0, spring);
        } else if !editing && target > 0.5 {
            self.st.folder_edit_anim.go(now, 0.0, spring);
        }
        self.dirty |= topic::VIEW;
        if !self.st.folder_edit_anim.settled(now) {
            self.schedule_folder_edit_frame();
        } else {
            self.folder_edit_fast_timer(false);
        }
    }
    fn place_caret(&mut self, n: usize, slot: Slot, f: Field, x: f32, select: bool) {
        if self.composing() {
            self.cancel_ime();
        }
        let Some((left, size)) = self.screens[n].surface(slot).and_then(|s| s.page.edit(f).map(|(r, q)| (r.x + s.rect.x, q))) else { return };
        let sh = self.gfx.shared.clone();
        let Some(t) = self.st.drafts.get_mut(&f) else { return };
        let shown = if f == Field::WifiPassword { "•".repeat(t.len()) } else { t.text.clone() };
        t.place(sh.char_at(&shown, size, 400, x - left), select);
        self.dirty |= topic::EDIT;
    }
    /// Typing into a field; `true` when it changed the text.
    fn edit_key(&mut self, f: Field, k: VIRTUAL_KEY, ctrl: bool, shift: bool) -> bool {
        let host = self.link_host();
        let t = self.st.drafts.entry(f).or_default();
        let before = t.text.clone();
        match k {
            VK_LEFT => t.go(if ctrl { Move::WordLeft } else { Move::Left }, shift),
            VK_RIGHT => t.go(if ctrl { Move::WordRight } else { Move::Right }, shift),
            VK_HOME => t.go(Move::Start, shift),
            VK_END => t.go(Move::End, shift),
            VK_BACK => t.delete(if ctrl { Move::WordLeft } else { Move::Left }),
            VK_DELETE => t.delete(if ctrl { Move::WordRight } else { Move::Right }),
            VK_A if ctrl => t.select_all(),
            VK_C | VK_X | VK_INSERT if ctrl => {
                let s = t.selected();
                // A password is never copied out.
                if !s.is_empty() && f != Field::WifiPassword {
                    clipboard::write(host, &clipboard::Clip::Text(s));
                    if k == VK_X {
                        t.insert("");
                    }
                }
            }
            VK_V if ctrl => {
                if let Some(clipboard::Clip::Text(s)) = clipboard::read(host) {
                    t.insert(&s);
                }
            }
            _ => return false,
        }
        self.dirty |= topic::EDIT;
        self.st.drafts[&f].text != before
    }
    pub fn ime(&mut self, ime: win::Ime) {
        if self.shown.menu.is_some() {
            return;
        }
        if self.st.field.is_none() {
            self.set_field(self.home_field());
        }
        let Some(f) = self.st.field else { return };
        self.show_focus(None);
        match ime {
            win::Ime::Preedit(s, cursor) => {
                self.st.drafts.entry(f).or_default().set_preedit(&s, cursor);
                self.dirty |= topic::EDIT;
            }
            win::Ime::Commit(s) => {
                let changed = !s.is_empty();
                self.st.drafts.entry(f).or_default().commit_preedit(&s);
                self.dirty |= topic::EDIT;
                if changed {
                    self.edited(f);
                }
            }
            win::Ime::End => {
                if let Some(t) = self.st.drafts.get_mut(&f) {
                    if t.preedit.take().is_some() {
                        self.dirty |= topic::EDIT;
                    }
                }
            }
        }
    }
    pub fn typed(&mut self, c: char) {
        if self.key_used || c.is_control() || win::held(VK_CONTROL) && !win::held(VK_MENU) {
            return;
        }
        if self.shown.menu.is_some() {
            return;
        }
        if self.st.field.is_none() {
            self.set_field(self.home_field());
        }
        let Some(f) = self.st.field else { return };
        self.show_focus(None);
        self.st.drafts.entry(f).or_default().insert(c.encode_utf8(&mut [0; 4]));
        self.dirty |= topic::EDIT;
        self.edited(f);
    }
    /// The text of a field is different now.
    pub fn edited(&mut self, f: Field) {
        match f {
            Field::Search => {
                (self.st.results, self.st.selected) = (crate::search::results(&self.st, self.st.draft(f)), 0);
                self.later(Tick::Files, 120);
                self.dirty |= topic::SEARCH;
            }
            Field::Town => self.later(Tick::Towns, 350),
            Field::Filter => self.filter_switcher(),
            Field::Clips => self.first_clip(),
            _ => {}
        }
    }

    // The keyboard.

    fn key_down(&mut self, k: u16) {
        let k = VIRTUAL_KEY(k);
        self.key_used = false;
        if self.composing() {
            return;
        }
        let (ctrl, shift) = (win::held(VK_CONTROL), win::held(VK_SHIFT));
        if let Grab::Tray(ctx) = &self.grab {
            if k == VK_ESCAPE {
                let (n, restore) = (ctx.n, ctx.restore);
                win::capture(None);
                self.grab = Grab::None;
                self.cancel_tray_drag();
                self.restore_tray_focus(n, restore);
            }
            return;
        }
        if self.shown.panel.is_none() && self.shown.menu.is_none() {
            return;
        }
        let menu = self.shown.menu.is_some();
        let searching = self.panel() == Some(&What::Start) && !self.st.draft(Field::Search).trim().is_empty();
        if matches!(self.grab, Grab::Start) {
            if k == VK_ESCAPE {
                win::capture(None);
                self.grab = Grab::None;
                self.cancel_start_drag();
            }
            return;
        }
        match k {
            VK_ESCAPE if menu => return self.close_menu(),
            VK_ESCAPE => {
                match self.st.field {
                    Some(f) if !self.st.draft(f).is_empty() && matches!(f, Field::Search | Field::Filter | Field::Clips) => {
                        self.st.drafts.insert(f, TextBox::default());
                        self.dirty |= topic::EDIT;
                        self.edited(f);
                    }
                    Some(Field::FolderName) => {
                        self.cancel_start_folder_edit();
                        return;
                    }
                    Some(Field::WifiPassword) => {
                        self.set_field(None);
                        self.forget_password();
                        self.dirty |= topic::VIEW;
                    }
                    _ if self.panel() == Some(&What::Start) && self.st.start_folder.is_some() => {
                        self.open_start_folder(None);
                        return;
                    }
                    _ => self.close(true),
                }
                return;
            }
            _ if self.clips_key(k, ctrl) => return,
            VK_TAB => return self.step(if shift { -1 } else { 1 }),
            VK_UP | VK_DOWN if menu => return self.step(if k == VK_UP { -1 } else { 1 }),
            VK_UP | VK_DOWN if searching && self.focus.is_none() => {
                let n = self.st.results.len().min(crate::views::start::ROWS);
                if n > 0 {
                    self.st.selected = (self.st.selected + if k == VK_UP { n - 1 } else { 1 }) % n;
                    self.dirty |= topic::SEARCH;
                }
                return;
            }
            VK_RETURN if self.focus.is_none() => {
                if searching {
                    let hit = self.st.results.get(self.st.selected).cloned();
                    if let Some(h) = hit {
                        let admin = h.more.iter().find(|m| ctrl && matches!(m.2, Act::Admin(_))).map(|m| m.2.clone());
                        self.act(admin.unwrap_or(h.act), self.keyboard());
                    }
                } else if let Some(f) = self.st.field {
                    self.submit(f);
                } else if let Some(What::Welcome(n)) = self.panel() {
                    let next = if *n < 2 { Act::Open(What::Welcome(n + 1)) } else { Act::Close };
                    self.act(next, self.keyboard());
                }
                return;
            }
            VK_RETURN | VK_SPACE if self.focus.is_some() => {
                self.key_used = true;
                return self.press_focus(false);
            }
            VK_APPS | VK_F10 if (k == VK_APPS || shift) && !menu => return self.press_focus(true),
            _ => {}
        }
        if let (Some(f), None) = (self.st.field, self.focus) {
            if self.edit_key(f, k, ctrl, shift) {
                self.edited(f);
            }
            if !matches!(k, VK_UP | VK_DOWN) {
                return;
            }
        }
        match k {
            VK_LEFT | VK_RIGHT if self.nudge(if k == VK_LEFT { -0.05 } else { 0.05 }) => {}
            VK_LEFT => self.go(-1.0, 0.0),
            VK_RIGHT => self.go(1.0, 0.0),
            VK_UP => self.go(0.0, -1.0),
            VK_DOWN => self.go(0.0, 1.0),
            _ => {}
        }
    }
    /// An action started from the keyboard happens on the open panel.
    pub fn keyboard(&self) -> At {
        let monitor = self.shown.panel.as_ref().map_or(self.st.monitor, |p| p.monitor);
        let r = self.screens.iter().find(|s| s.m.id == monitor).and_then(|s| s.island(Island::Pill)).unwrap_or_default();
        At { monitor, slot: Slot::Pop, from: r, x: r.cx(), y: r.y }
    }
    /// The surface that has the keyboard.
    pub fn front(&self) -> Option<(usize, Slot)> {
        let p = self.shown.menu.as_ref().or(self.shown.panel.as_ref())?;
        let n = self.screens.iter().position(|s| s.m.id == p.monitor)?;
        let slot = [Slot::Menu, Slot::Sheet, Slot::Pop].into_iter().find(|s| self.screens[n].surface(*s).is_some());
        Some((n, slot.or_else(|| crate::overlay::grows_from(&self.st, &p.what).map(Slot::Bar))?))
    }
    /// Move the focus along the reading order.
    fn step(&mut self, by: isize) {
        let Some((n, slot)) = self.front() else { return };
        let Some(s) = self.screens[n].surface(slot) else { return };
        let all = s.page.order();
        if all.is_empty() {
            return;
        }
        let now = self.focus.filter(|f| f.1 == slot).and_then(|f| all.iter().position(|p| *p == f.2));
        let next = match now {
            Some(i) => (i as isize + by).rem_euclid(all.len() as isize) as usize,
            None if by < 0 => all.len() - 1,
            // From a field to what comes after it.
            None => {
                let field = self.st.field.and_then(|f| all.iter().position(|p| matches!(s.page.spot(*p).map(|s| &s.act), Some(Act::Field(g)) if *g == f)));
                field.map_or(0, |i| (i + 1) % all.len())
            }
        };
        self.focus_on(n, slot, all[next]);
    }
    /// Move the focus to the nearest place in a direction.
    fn go(&mut self, dx: f32, dy: f32) {
        let Some((n, slot)) = self.front() else { return };
        let Some(s) = self.screens[n].surface(slot) else { return };
        let all: Vec<(Place, Rect)> = s.page.order().into_iter().filter_map(|p| Some((p, s.page.place(p)?))).collect();
        let here = match self.focus.filter(|f| f.1 == slot).and_then(|f| s.page.place(f.2)) {
            Some(r) => r,
            None => match self.st.field.and_then(|f| s.page.edit(f)) {
                Some((r, _)) => r,
                None => return self.step(1),
            },
        };
        let best = all
            .into_iter()
            .filter_map(|(p, r)| {
                let (ox, oy) = (r.cx() - here.cx(), r.cy() - here.cy());
                let (along, across) = if dx != 0.0 { (ox * dx, (oy.abs() - (r.h + here.h) / 2.0).max(0.0)) } else { (oy * dy, (ox.abs() - (r.w + here.w) / 2.0).max(0.0)) };
                let edge = if dx != 0.0 { along - (r.w + here.w) / 2.0 } else { along - (r.h + here.h) / 2.0 };
                (edge > -4.0 && along > 1.0).then(|| (p, edge.max(0.0) + across * 3.0 + if dx != 0.0 { oy.abs() } else { ox.abs() } * 0.2))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((p, _)) = best {
            self.focus_on(n, slot, p);
        }
    }
    fn focus_on(&mut self, n: usize, slot: Slot, p: Place) {
        let act = self.screens[n].spot(slot, p).map(|s| s.0.act.clone());
        if let Some(Act::Field(f)) = act {
            // A field shows its own caret.
            self.show_focus(None);
            self.set_field(Some(f));
            return;
        }
        if self.st.field.is_some() && self.st.field != self.home_field() {
            self.set_field(None);
        }
        self.show_focus(Some((self.screens[n].input, slot, p)));
    }
    pub fn show_focus(&mut self, f: Option<(isize, Slot, Place)>) {
        if f.is_none() && self.focus.is_none() {
            return;
        }
        if let Some((w, slot, _)) = self.focus.filter(|o| f.is_none_or(|n| (n.0, n.1) != (o.0, o.1))) {
            if let Some(n) = self.index(w) {
                let _ = self.screens[n].with(&self.st, self.motion, slot, |cx, s| s.page.focus(cx, &s.what.clone(), None));
            }
        }
        self.focus = f;
        if let Some((w, slot, p)) = f {
            if let Some(n) = self.index(w) {
                let _ = self.screens[n].with(&self.st, self.motion, slot, |cx, s| s.page.focus(cx, &s.what.clone(), Some(p)));
                self.focus_name = self.screens[n].spot(slot, p).map(|s| s.0.label.clone()).unwrap_or_default();
            }
        }
        crate::uia::focused(self);
    }
    fn press_focus(&mut self, menu: bool) {
        let Some((w, slot, p)) = self.focus else { return };
        let Some(n) = self.index(w) else { return };
        let Some((s, r)) = self.screens[n].spot(slot, p).map(|(s, r)| (s.clone(), r)) else { return };
        // Shift+F10 opens the normal menu, never the Shift+right click action (End task).
        let act = if menu { s.alt } else { s.act };
        let (x, y) = if matches!(act, Act::Tray(_) | Act::TrayMenu(_)) { r.center_point() } else { (r.x, r.bottom()) };
        self.act(act, At { monitor: self.screens[n].m.id, slot, from: r, x, y });
    }
    /// Arrow keys on a slider change it.
    fn nudge(&mut self, by: f32) -> bool {
        let Some((w, slot, p)) = self.focus else { return false };
        let Some(n) = self.index(w) else { return false };
        let Some((Act::Slide(s), v)) = self.screens[n].spot(slot, p).map(|(s, _)| (s.act.clone(), s.value)) else { return false };
        // A row count moves by whole rows, whatever the length of its range.
        let step = if s == Slide::StartRows { by.signum() / (smooth_core::config::SearchCfg::START_ROWS_MAX - smooth_core::config::SearchCfg::START_ROWS_MIN) as f32 } else { by };
        self.slide_to(&s, (v + step).clamp(0.0, 1.0));
        self.slide_end(&s);
        true
    }
    /// After repainting: places have new numbers or are gone, and pages may be new.
    pub fn check_focus(&mut self) {
        // A list changed under its chrome: a place kept by number would be another control.
        let swapped: Vec<(isize, Slot)> = self.screens.iter_mut().flat_map(|s| s.swapped().into_iter().map(move |slot| (s.input, slot))).collect();
        if let Some((w, slot, p)) = self.focus.filter(|f| swapped.contains(&(f.0, f.1))) {
            // The tab that was pressed is still there, and the keyboard goes on from it.
            let name = self.index(w).and_then(|n| self.screens[n].spot(slot, p)).map(|s| s.0.label.as_str());
            if name != Some(self.focus_name.as_str()) {
                self.show_focus(None);
            }
        }
        if self.hover.is_some_and(|h| swapped.contains(&(h.0, h.1))) {
            self.hover = None;
        }
        if std::mem::take(&mut self.focus_tray) && self.panel() == Some(&What::Quick(Quick::Main)) && self.shown.menu.is_none() {
            if let Some((n, slot)) = self.front() {
                let p = self.screens[n].surface(slot).and_then(|s| first_tray(s.page.order().into_iter().filter_map(|p| Some((p, &s.page.spot(p)?.act)))));
                if let Some(p) = p {
                    self.focus_on(n, slot, p);
                }
            }
        } else if let Some((w, slot, p)) = self.focus {
            let there = self.index(w).is_some_and(|n| self.screens[n].spot(slot, p).is_some());
            self.show_focus(there.then_some((w, slot, p)));
        }
        if let (Some((w, x, y)), Grab::None) = (self.pointer, &self.grab) {
            if let Some(n) = self.index(w) {
                let over = self.hover;
                let hit = self.screens[n].hit(&self.st, x, y).map(|(s, p)| (w, s, p));
                if hit == over {
                    if let Some((_, slot, place)) = over {
                        let _ = self.screens[n].with(&self.st, self.motion, slot, |cx, s| s.page.hover(cx, place));
                    }
                } else {
                    self.point(n, Some((x, y)));
                }
            }
        }
        if self.st.field.is_some() {
            if let Some((n, slot)) = self.front() {
                let s = &self.screens[n];
                if let Some(r) = s.surface(slot).and_then(|f| Some(f.page.caret()?.offset(f.rect.x, f.rect.y))) {
                    let r = crate::surface::px(r, s.scale);
                    win::caret(s.input, r.x as i32 - s.input_bounds.0, r.y as i32 - s.input_bounds.1, r.h as i32);
                }
            }
        }
    }

    // Keys pressed anywhere, from the hook.

    pub fn key(&mut self, k: keys::Key) {
        use keys::Key;
        let toggle = |a: &mut App, w: What, any: bool| {
            let here = a.here();
            let open = a.shown.panel.as_ref().filter(|_| !a.soft).map(|p| (&p.what, p.monitor));
            match answer(open, &w, here, any) {
                Answer::Close => a.close(true),
                Answer::Open => a.open(w, Some(here), None),
                Answer::Move => {
                    // The keyboard goes back to the same window as before.
                    let before = a.before;
                    a.close(false);
                    a.before = before;
                    a.open(w, Some(here), None)
                }
            }
        };
        match k {
            Key::Win => toggle(self, What::Start, true),
            Key::Search => toggle(self, What::Start, false),
            Key::Clips => toggle(self, What::Clips, false),
            Key::Sound => toggle(self, What::Quick(Quick::Sound), false),
            Key::Quick => toggle(self, What::Quick(Quick::Main), false),
            Key::Notifications => {
                if self.panel() == Some(&What::Home) && self.st.tab != Tab::Notes {
                    self.set_field(None);
                    self.st.tab = Tab::Notes;
                    self.open(What::Home, Some(self.here()), None);
                } else {
                    self.st.tab = Tab::Notes;
                    toggle(self, What::Home, false);
                }
            }
            Key::Tray => {
                self.open(What::Quick(Quick::Main), Some(self.here()), None);
                // The icons only have places once Quick settings has been painted.
                self.focus_tray = true;
            }
            Key::App(n, new) => {
                // Counted along the bar of the main screen, whatever the others show.
                let at = At { monitor: self.st.main, ..self.keyboard() };
                if let Some(id) = self.st.tasks_on(at.monitor).get(n).map(|t| t.id.clone()) {
                    self.act(if new { Act::NewWindow(id) } else { Act::App(id) }, at);
                }
            }
            Key::VolumeUp => self.volume(2),
            Key::VolumeDown => self.volume(-2),
            Key::Mute => {
                let _ = self.to.audio.send(audio::Cmd::ToggleMute);
                self.st.sound.muted ^= true;
                self.volume_shown();
            }
            Key::Switch(back) => {
                if self.st.switch.is_empty() {
                    self.windows();
                    self.switch_all = self.st.wins.iter().map(|w| w.hwnd).collect();
                    self.st.switch = self.switch_all.clone();
                    self.st.selected = 0;
                    self.st.drafts.remove(&Field::Filter);
                    // A quick press switches at once, without showing anything.
                    self.after(Tick::Switcher, 90);
                }
                self.choose(if back { -1 } else { 1 });
            }
            Key::Native(k, shift) => self.native(VIRTUAL_KEY(k), shift),
            Key::SwitchKey(k) => self.switch_key(VIRTUAL_KEY(k)),
            Key::SwitchDone => {
                let to = self.st.switch.get(self.st.selected).copied();
                self.end_switch(to.is_none());
                if let Some(h) = to {
                    wins::activate(h);
                }
            }
        }
    }
    /// What Windows does with Win and a letter. Only asked for when Windows did not get to see the keys.
    fn native(&mut self, k: VIRTUAL_KEY, shift: bool) {
        let program = match k {
            VK_L => return util::session::lock(),
            VK_UP | VK_DOWN => return wins::resize(wins::foreground(), k == VK_UP),
            VK_S if shift => "ms-screenclip:",
            VK_G => "ms-gamebar:",
            VK_I => "ms-settings:",
            VK_P => "DisplaySwitch.exe",
            VK_E => "explorer.exe",
            VK_R => {
                self.close(false);
                return util::thread("run", || {
                    taskbar::run_dialog();
                });
            }
            VK_D | VK_M => return self.show_desktop(),
            _ => return,
        };
        self.close(false);
        util::thread("open", move || {
            util::run(program, "", false);
        });
    }
    fn choose(&mut self, by: isize) {
        let n = self.st.switch.len();
        if n > 0 {
            self.st.selected = (self.st.selected as isize + by).rem_euclid(n as isize) as usize;
            self.dirty |= topic::VIEW;
        }
    }
    pub fn open_switcher(&mut self) {
        if keys::SWITCHING.load(Relaxed) && !self.switch_all.is_empty() {
            self.open(What::Switcher, Some(self.here()), None);
        }
    }
    fn end_switch(&mut self, back: bool) {
        if self.panel() == Some(&What::Switcher) {
            self.close(back);
        } else {
            self.clear_switch();
        }
    }
    pub fn clear_switch(&mut self) {
        self.cancel(Tick::Switcher);
        keys::SWITCHING.store(false, Relaxed);
        self.st.switch.clear();
        self.switch_all.clear();
    }
    fn switch_key(&mut self, k: VIRTUAL_KEY) {
        let filter = !self.st.draft(Field::Filter).is_empty();
        match k {
            VK_ESCAPE => return self.end_switch(true),
            VK_LEFT => return self.choose(-1),
            VK_RIGHT => return self.choose(1),
            VK_UP | VK_DOWN => return self.go_switcher(if k == VK_UP { -1.0 } else { 1.0 }),
            VK_DELETE => {
                if let Some(h) = self.st.switch.get(self.st.selected).copied() {
                    wins::close(h);
                    self.st.wins.retain(|x| x.hwnd != h);
                    self.st.switch.retain(|x| *x != h);
                    self.switch_all.retain(|x| *x != h);
                    self.st.selected = self.st.selected.min(self.st.switch.len().saturating_sub(1));
                    self.dirty |= topic::ALL;
                }
                return;
            }
            VK_RETURN => return self.key(keys::Key::SwitchDone),
            VIRTUAL_KEY(0x31..=0x39) if !filter => {
                let i = (k.0 - VK_1.0) as usize;
                if i < self.st.switch.len() {
                    self.st.selected = i;
                    self.key(keys::Key::SwitchDone);
                }
                return;
            }
            VK_BACK => self.st.drafts.entry(Field::Filter).or_default().delete(Move::Left),
            _ => {
                let c = unsafe { char::from_u32(MapVirtualKeyW(k.0 as u32, MAPVK_VK_TO_CHAR) & 0xffff) };
                let Some(c) = c.filter(|c| c.is_alphanumeric() || *c == ' ') else { return };
                self.st.drafts.entry(Field::Filter).or_default().insert(&c.to_lowercase().to_string());
            }
        }
        self.filter_switcher();
    }
    /// One row up or down.
    fn go_switcher(&mut self, dy: f32) {
        let Some((n, slot)) = self.front() else { return };
        let Some(s) = self.screens[n].surface(slot) else { return };
        let Some(here) = s.page.out.spots.get(self.st.selected).map(|s| s.r) else { return };
        let best = s.page.out.spots.iter().enumerate().filter(|(_, s)| (s.r.y - here.y) * dy > 1.0).min_by(|a, b| {
            let d = |r: &Rect| (r.y - here.y).abs() * 10.0 + (r.cx() - here.cx()).abs();
            d(&a.1.r).total_cmp(&d(&b.1.r))
        });
        if let Some((i, _)) = best {
            self.st.selected = i;
            self.dirty |= topic::VIEW;
        }
    }
    fn filter_switcher(&mut self) {
        let q = self.st.draft(Field::Filter).trim().to_string();
        let st = &self.st;
        let fits = |h: &isize| {
            let Some(w) = st.wins.iter().find(|w| w.hwnd == *h) else { return false };
            let app = st.owner.get(h).map(|o| st.app_name(o)).unwrap_or_default();
            q.is_empty() || smooth_core::search::score(&q, &app).max(smooth_core::search::score(&q, &w.title)).is_some()
        };
        let v: Vec<isize> = self.switch_all.iter().filter(|h| fits(h)).copied().collect();
        self.st.switch = v;
        self.st.selected = 0;
        self.dirty |= topic::VIEW | topic::EDIT;
        if self.waiting(Tick::Switcher) {
            self.later(Tick::Switcher, 0);
        }
    }

    /// Put a panel that opened by itself under the user's control.
    fn keep_open(&mut self, h: isize) {
        self.soft = false;
        self.cancel(Tick::Unhover);
        if !self.run.hands_off {
            let front = wins::foreground();
            if !self.screens.iter().any(|s| s.input == front) {
                self.before = front;
            }
            win::focus(h);
        }
    }

    // Dragging from other programs.

    pub fn dragged(&mut self, h: isize, at: Option<(i32, i32)>) {
        let Some(n) = self.index(h) else { return };
        match at {
            Some((sx, sy)) => {
                self.last = (sx, sy);
                self.at_the_edge(n);
                let (x, y) = self.screens[n].desktop_point(sx, sy);
                let on_pill = matches!(self.screens[n].hit(&self.st, x, y), Some((Slot::Bar(Island::Pill), _)));
                if on_pill && self.shown.panel.is_none() && self.st.cfg.home.stash {
                    (self.st.tab, self.st.day) = (Tab::Stash, self.st.today());
                    if let (m, Some(r)) = (self.screens[n].m.id, self.screens[n].island(Island::Pill)) {
                        self.open_soft(What::Home, m, r);
                    }
                }
                self.cancel(Tick::Unhover);
            }
            None => self.after(Tick::Unhover, 350),
        }
    }
    pub fn dropped(&mut self, _h: isize, files: Vec<String>, text: Option<String>) {
        use smooth_core::stash::StashKind;
        if !files.is_empty() {
            self.keep(StashKind::Files(files));
        } else if let Some(t) = text.filter(|t| !t.trim().is_empty()) {
            self.keep(StashKind::Text(t));
        }
        self.after(Tick::Unhover, 1200);
    }
    /// Asked for by a screen reader.
    pub fn asked(&mut self, h: isize, id: usize, what: Ask) {
        let Some((slot, place)) = crate::uia::decode(id) else { return };
        let Some(n) = self.index(h) else { return };
        let Some((s, r)) = self.screens[n].spot(slot, place).map(|(s, r)| (s.clone(), r)) else { return };
        match (what, &s.act) {
            (Ask::Focus, _) => self.focus_on(n, slot, place),
            (Ask::Value(v), Act::Slide(x)) => {
                self.slide_to(x, v);
                self.slide_end(x);
            }
            (Ask::Text(t), Act::Field(f)) => {
                self.set_field(Some(*f));
                self.st.drafts.insert(*f, TextBox::new(&t));
                self.dirty |= topic::EDIT;
                self.edited(*f);
            }
            _ => self.act(s.act, At { monitor: self.screens[n].m.id, slot, from: r, x: r.x, y: r.bottom() }),
        }
    }

    /// Beside the pointer, far enough for its shadow not to change the colour being picked.
    pub fn cursor_tip(&mut self, text: String, x: i32, y: i32) {
        let id = util::monitor_at(x, y);
        let Some(s) = self.screens.iter().find(|s| s.m.id == id) else { return };
        let (ux, uy) = s.point(x - s.m.x, y - s.m.y);
        let side = if ux + 180.0 > s.ctx.w { -90.0 } else { 90.0 };
        self.shown.picker = Some(Panel { what: What::Tip(text), monitor: id, from: rect(ux + side - 20.0, uy + 10.0, 40.0, 20.0) });
        self.dirty |= topic::VIEW;
    }
}

fn first_tray<'a>(mut spots: impl Iterator<Item = (Place, &'a Act)>) -> Option<Place> {
    spots.find_map(|(p, a)| matches!(a, Act::Tray(_)).then_some(p))
}

/// What a key for a panel does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Open,
    Close,
    /// What is open is on another screen than the pointer.
    Move,
}
/// `open`: the panel that is open and its screen. `any`: the key closes every panel, not only its own.
fn answer(open: Option<(&What, isize)>, key: &What, here: isize, any: bool) -> Answer {
    match open {
        Some((w, _)) if !any && w != key => Answer::Open,
        Some((_, screen)) if screen == here => Answer::Close,
        Some(_) => Answer::Move,
        None => Answer::Open,
    }
}

fn pointer_moved(origin: &mut Option<(i32, i32)>, at: (i32, i32)) -> bool {
    match *origin {
        Some(start) if (at.0 - start.0).abs().max((at.1 - start.1).abs()) <= 4 => false,
        Some(_) => {
            *origin = None;
            true
        }
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win_b_skips_controls_and_hidden_icons() {
        let controls = [(Place::Chrome(0), &Act::Wifi(true))];
        assert_eq!(first_tray(controls.into_iter()), None);
        let icons = [(Place::Chrome(1), &Act::Tray(3)), (Place::Chrome(2), &Act::Tray(6))];
        assert_eq!(first_tray(controls.into_iter().chain(icons)), Some(Place::Chrome(1)));
    }

    #[test]
    fn a_key_opens_its_panel_where_the_pointer_is() {
        let (start, home, clips) = (What::Start, What::Home, What::Clips);
        assert_eq!(answer(None, &start, 1, true), Answer::Open);
        assert_eq!(answer(Some((&start, 1)), &start, 1, true), Answer::Close);
        assert_eq!(answer(Some((&start, 1)), &start, 2, true), Answer::Move);
        // The Windows key closes whatever is open, but only on its own screen.
        assert_eq!(answer(Some((&home, 1)), &start, 1, true), Answer::Close);
        assert_eq!(answer(Some((&home, 1)), &start, 2, true), Answer::Move);
        assert_eq!(answer(Some((&start, 1)), &clips, 1, false), Answer::Open);
        assert_eq!(answer(Some((&clips, 1)), &clips, 2, false), Answer::Move);
    }

    #[test]
    fn tray_reorder_spans_rows_and_keeps_absent_icons_in_place() {
        let order: Vec<String> = ["a", "missing", "b", "c", "d", "e", "f", "g", "h", "i", "j"].into_iter().map(String::from).collect();
        let visible = |o: &[String]| o.iter().filter(|k| *k != "missing").cloned().collect::<Vec<_>>();
        let keys = visible(&order);
        assert_eq!(tray_order_with_gap(&order, &keys, "a", 0), None, "its own gap does nothing");
        assert_eq!(tray_order_with_gap(&order, &keys, "a", 1), None, "its own right gap does nothing");
        // Moving the first icon past the fifth visible slot: the absent icon stays at index 1.
        let got = tray_order_with_gap(&order, &keys, "a", 5).unwrap();
        assert_eq!(got, ["b", "missing", "c", "d", "e", "a", "f", "g", "h", "i", "j"]);
        // From the first row to the second row's end.
        let keys = visible(&got);
        let got = tray_order_with_gap(&got, &keys, "a", keys.len()).unwrap();
        assert_eq!(got, ["b", "missing", "c", "d", "e", "f", "g", "h", "i", "j", "a"]);
        // Back from the end of the second row to the front.
        let keys = visible(&got);
        let got = tray_order_with_gap(&got, &keys, "a", 0).unwrap();
        assert_eq!(got, ["a", "missing", "b", "c", "d", "e", "f", "g", "h", "i", "j"]);
    }

    #[test]
    fn tray_grid_gap_follows_rows_and_last_short_row() {
        let slots: Vec<Rect> = (0..9).map(|i| rect(19.0 + (i % 8) as f32 * 44.0, 500.0 + (i / 8) as f32 * 42.0, 38.0, 38.0)).collect();
        // Second row, right of its only icon: after everything, not back in the first row.
        assert_eq!(tray_grid_gap(&slots, (300.0, 560.0)), 9);
        // Second row, left of its only icon: starts the second row.
        assert_eq!(tray_grid_gap(&slots, (5.0, 560.0)), 8);
        // First row, between the second and third icons.
        assert_eq!(tray_grid_gap(&slots, (90.0, 505.0)), 2);
        // Far right of the first row: before the second row.
        assert_eq!(tray_grid_gap(&slots, (900.0, 505.0)), 8);
        // Far left of the first row: before everything.
        assert_eq!(tray_grid_gap(&slots, (-20.0, 505.0)), 0);
    }

    #[test]
    fn tray_fade_out_keeps_its_target_until_gone() {
        let now = Instant::now();
        let spring = Some(smooth_motion::Spring::new(22.0, 1.0));
        let slot = rect(10.0, 10.0, 38.0, 38.0);
        let key = "icon".to_string();
        let mut map = HashMap::new();
        let target = [(key.clone(), slot)];
        // Born and settled in place.
        assert!(sync_tray_map(&mut map, &target, None, now, spring));
        let settled = now + Duration::from_millis(500);
        assert!(!sync_tray_map(&mut map, &target, None, settled, spring));
        // Removed: the fade starts around the centre with a smaller size...
        let leave = settled + Duration::from_millis(100);
        assert!(sync_tray_map(&mut map, &[], None, leave, spring));
        let small_x = map[&key].x.target();
        assert!(small_x > slot.x + 1.0, "the leaving target is inset from the slot");
        // ...and later frames keep that same target instead of shrinking it again.
        let next = leave + Duration::from_millis(16);
        assert!(sync_tray_map(&mut map, &[], None, next, spring));
        assert_eq!(map[&key].x.target(), small_x);
        let gone = next + Duration::from_secs(2);
        assert!(!sync_tray_map(&mut map, &[], None, gone, spring));
        assert!(!map.contains_key(&key), "a settled fade is removed");
    }

    #[test]
    fn switcher_ignores_still_cursor_until_it_moves() {
        let mut origin = Some((500, 300));
        assert!(!pointer_moved(&mut origin, (500, 300)));
        assert!(!pointer_moved(&mut origin, (504, 297)));
        assert_eq!(origin, Some((500, 300)));
        assert!(pointer_moved(&mut origin, (505, 300)));
        assert_eq!(origin, None);
        assert!(pointer_moved(&mut origin, (500, 300)));
    }
}
