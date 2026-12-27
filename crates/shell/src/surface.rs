//! A piece of glass together with what is in it. Painting happens only here; everything that
//! moves is handed to the compositor.
use crate::folder_motion::FolderMotion;
use crate::state::{Act, Field, State, What};
use crate::ui::{draw_sprite, Ctx, Drawn, Out, Role, Spot, Sprite, Ui};
use crate::views;
use smooth_compose::glass::{fade, go, scale, zoom};
use smooth_compose::parts::{glide, soft_edges, soft_edges_effect, Caret, Frame, Lens, Marquee, Wave};
use smooth_compose::play;
use smooth_compose::{Gfx, Glass, GlassStyle, Layer, Shape};
use smooth_core::color::Color;
use smooth_core::config::Edge;
use smooth_core::{rect, Rect};
use smooth_motion::{Motion, Spring};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::UI::Composition::*;
use windows_numerics::{Vector2, Vector3};

/// What painting needs to know.
pub struct Cx<'a> {
    pub gfx: &'a Rc<Gfx>,
    pub st: &'a State,
    pub motion: Motion,
    pub ctx: Ctx,
    pub scale: f32,
    pub lens: &'a Lens,
}

const TILE: f32 = 480.0;
/// Where strip `i` begins and how high it is. It ends on a whole pixel, or two strips would share one,
/// and what is translucent would show a line there.
fn strip(i: i32, total: f32, k: f32) -> (f32, f32) {
    let tile = tile(k);
    let y = i as f32 * tile;
    // A hair less than whole pixels, as layers round up.
    (y, (tile - 0.01 / k).min(total - y).max(1.0))
}
fn tile(k: f32) -> f32 {
    (TILE * k).round() / k
}
/// How much an icon grows right under the pointer.
const GROWTH: f32 = 1.4;

pub fn px(r: Rect, k: f32) -> Rect {
    let (x, y) = ((r.x * k).round(), (r.y * k).round());
    rect(x, y, (r.right() * k).round() - x, (r.bottom() * k).round() - y)
}

/// One of the clickable places of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Chrome(usize),
    Body(usize),
    /// The transparent input guard of an open folder: it stands between the folder's card
    /// and everything else on the page. A click on it only asks for the folder to close.
    Guard,
}

/// The scrolled part. It is painted in strips, and only the ones near the view exist.
struct Body {
    clip: ContainerVisual,
    scroller: ContainerVisual,
    strips: BTreeMap<i32, Layer>,
    hover: Frame,
    ring: Option<Frame>,
    focus: Option<Frame>,
    caret: Option<Caret>,
    thumb: SpriteVisual,
    area: Rect,
    total: f32,
    scroll: f32,
    out: Out,
}

impl Body {
    fn new(cx: &Cx, host: &ContainerVisual, area: Rect, total: f32) -> Result<Body> {
        let c = &cx.gfx.compositor;
        let k = cx.scale;
        let a = px(area, k);
        let clip = c.CreateContainerVisual()?;
        clip.SetOffset(Vector3 { X: a.x, Y: a.y, Z: 0.0 })?;
        clip.SetSize(Vector2 { X: a.w, Y: a.h })?;
        clip.SetClip(&c.CreateInsetClip()?)?;
        let scroller = c.CreateContainerVisual()?;
        clip.Children()?.InsertAtTop(&scroller)?;
        let hover = Frame::new(cx.gfx, (a.w, total * k), 0.0, cx.st.pal.glow)?;
        scroller.Children()?.InsertAtTop(&hover.visual)?;
        let thumb = c.CreateSpriteVisual()?;
        thumb.SetBrush(&c.CreateColorBrushWithColor(smooth_compose::glass::ui_color(cx.st.pal.faint))?)?;
        thumb.SetOpacity(0.0)?;
        clip.Children()?.InsertAtTop(&thumb)?;
        host.Children()?.InsertAtTop(&clip)?;
        Ok(Body { clip, scroller, strips: BTreeMap::new(), hover, ring: None, focus: None, caret: None, thumb, area, total, scroll: 0.0, out: Out::default() })
    }
    fn paint(&mut self, cx: &Cx, w: &What, again: bool) -> Result<()> {
        let k = cx.scale;
        let tile = tile(k);
        let last = ((self.total / tile).ceil() as i32 - 1).max(0);
        let from = (((self.scroll - tile * 0.5) / tile).floor() as i32).clamp(0, last);
        let to = (((self.scroll + self.area.h + tile * 0.5) / tile).floor() as i32).clamp(0, last);
        let kids = self.scroller.Children()?;
        self.strips.retain(|i, l| {
            let keep = (from - !again as i32..=to + !again as i32).contains(i);
            if !keep {
                let _ = kids.Remove(&l.visual);
            }
            keep
        });
        for i in from..=to {
            if self.strips.contains_key(&i) && !again {
                continue;
            }
            let (y, _) = strip(i, self.total, k);
            // Keep the strip layers at a fixed height: resizing their drawing surfaces
            // every frame while the menu grows or shrinks is expensive. The viewport clip hides the tail.
            let h = tile;
            let fresh = !self.strips.contains_key(&i);
            if fresh {
                self.strips.insert(i, cx.gfx.layer()?);
            }
            let l = &self.strips[&i];
            let out = &mut self.out;
            l.paint(self.area.w, h, k, |p| {
                p.inner(rect(0.0, -y, self.area.w, self.total), |p| {
                    let mut ui = Ui::new(p, cx.st, cx.ctx);
                    views::body(&mut ui, w);
                    *out = ui.out;
                })
            })?;
            if fresh {
                let top = (y * k).round();
                l.visual.SetOffset(Vector3 { X: 0.0, Y: top, Z: 0.0 })?;
                if self.limit() > 0.0 {
                    soft_edges(cx.gfx, l, &self.scroller.cast()?, top, self.area.h * k, self.total * k, 26.0 * k)?;
                }
                kids.InsertAtBottom(&l.visual)?;
            }
        }
        match self.out.ring {
            Some((r, q)) => {
                if self.ring.is_none() {
                    let f = Frame::new(cx.gfx, (self.area.w * k, self.total * k), (2.0 * k).round(), cx.st.pal.accent)?;
                    kids.InsertAtTop(&f.visual)?;
                    self.ring = Some(f);
                }
                self.ring.as_ref().unwrap().go(px(r, k), q * k, cx.motion.follow(), Duration::ZERO)?;
            }
            None => {
                if let Some(f) = self.ring.take() {
                    kids.Remove(&f.visual)?;
                }
            }
        }
        match (self.out.caret, &self.caret) {
            (Some(r), Some(c)) => c.place(px(r, k))?,
            (Some(r), None) => {
                let c = Caret::new(cx.gfx, cx.st.pal.accent)?;
                kids.InsertAtTop(&c.visual)?;
                c.place(px(r, k))?;
                self.caret = Some(c);
            }
            (None, _) => {
                if let Some(c) = self.caret.take() {
                    kids.Remove(&c.visual)?;
                }
            }
        }
        Ok(())
    }
    /// A Start folder opening or closing changes only the viewport height; keep the
    /// layers and just resize the clip and frames, instead of making new ones every frame.
    fn resize(&mut self, cx: &Cx, area: Rect, total: f32) -> Result<()> {
        let k = cx.scale;
        let a = px(area, k);
        self.clip.SetOffset(Vector3 { X: a.x, Y: a.y, Z: 0.0 })?;
        self.clip.SetSize(Vector2 { X: a.w, Y: a.h })?;
        self.area = area;
        self.total = total;
        self.hover.resize(a.w, (total * k).max(1.0))?;
        // These are made for the size of the list; the next paint makes them anew.
        for f in [self.ring.take(), self.focus.take()].into_iter().flatten() {
            let _ = self.scroller.Children().and_then(|c| c.Remove(&f.visual));
        }
        self.scroll = self.scroll.clamp(0.0, self.limit());
        glide(&self.scroller, 0.0, -(self.scroll * k).round(), None)?;
        self.mark(k, None)
    }
    /// Scroll no further than it takes to see all of `r`.
    fn show(&mut self, cx: &Cx, w: &What, r: Rect) -> Result<()> {
        let spring = cx.motion.follow().map(|s| Spring::new(s.omega, 1.0));
        // Clear of the edges, where everything fades. At the top the heading above it comes along.
        const EDGE: f32 = 24.0;
        if r.y < 60.0 {
            self.go(cx, w, 0.0, spring)
        } else if r.y - EDGE < self.scroll {
            self.go(cx, w, r.y - EDGE, spring)
        } else if r.bottom() + EDGE > self.scroll + self.area.h {
            self.go(cx, w, r.bottom() + EDGE - self.area.h, spring)
        } else {
            Ok(())
        }
    }
    fn limit(&self) -> f32 {
        (self.total - self.area.h).max(0.0)
    }
    /// Put the mark on the right edge where the scrolling has got to.
    fn mark(&self, k: f32, spring: Option<Spring>) -> Result<()> {
        let h = (self.area.h * self.area.h / self.total.max(1.0)).max(24.0);
        let y = (self.area.h - h) * self.scroll / self.limit().max(1.0);
        self.thumb.SetSize(Vector2 { X: (3.0 * k).round(), Y: h * k })?;
        glide(&self.thumb, ((self.area.w - 4.0) * k).round(), y * k, spring)
    }
    fn go(&mut self, cx: &Cx, w: &What, to: f32, spring: Option<Spring>) -> Result<()> {
        let to = to.clamp(0.0, self.limit());
        if to == self.scroll {
            return Ok(());
        }
        self.scroll = to;
        self.paint(cx, w, false)?;
        glide(&self.scroller, 0.0, -(to * cx.scale).round(), spring)?;
        // Show for a moment where we are.
        self.mark(cx.scale, spring)?;
        let a = cx.gfx.compositor.CreateScalarKeyFrameAnimation()?;
        for (t, v) in [(0.1, 1.0), (0.6, 1.0), (1.0, 0.0)] {
            a.InsertKeyFrame(t, v)?;
        }
        a.SetDuration(smooth_compose::glass::span(Duration::from_millis(900)))?;
        self.thumb.StartAnimation(h!("Opacity"), &a)
    }
    /// Begin where the page before this one had got to.
    fn resume(&mut self, cx: &Cx, w: &What, at: f32) -> Result<()> {
        self.scroll = at.clamp(0.0, self.limit());
        self.paint(cx, w, false)?;
        glide(&self.scroller, 0.0, -(self.scroll * cx.scale).round(), None)?;
        self.mark(cx.scale, None)
    }
}

/// A sprite on screen. A picture has two parts: the outer one glides to its place and grows under
/// the pointer, the picture inside gives way and hops.
struct Live {
    sprite: Sprite,
    pic: Option<(ContainerVisual, Layer)>,
    dot: Option<Frame>,
}

/// What can happen to a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Poke {
    Down,
    Up,
    /// So many units high.
    Hop(f32),
    Dip,
}
/// How far a hop goes when something opens, and when it only comes to the front.
pub const LEAP: f32 = 15.0;
pub const STEP: f32 = 6.0;

/// One content of the glass. Another panel is a new page fading in; another list under the
/// same chrome keeps this page and cross-fades only the list.
/// The shared blurred layer of the pinned tiles that stay inactive while a folder is open.
/// It belongs to one `Body` and is thrown away with it when the body is rebuilt.
struct InactiveTiles {
    layer: Layer,
    effect: windows::UI::Composition::CompositionEffectBrush,
    dims: (i32, i32),
    /// Content coordinates of the visible window painted into the layer.
    region_top: f32,
    region_bottom: f32,
    /// Scroll target and viewport values the layer was painted for, and the soft-edge mask.
    scroll: f32,
    view_px: f32,
    total_px: f32,
    mask_origin_px: i32,
    mask: bool,
}

pub struct Page {
    root: ContainerVisual,
    above: ContainerVisual,
    chrome: Layer,
    size: Rect,
    body: Option<Body>,
    hover: Option<Frame>,
    ring: Option<Frame>,
    focus: Option<Frame>,
    caret: Option<Caret>,
    wave: Option<(Rect, Color, Wave)>,
    marquee: Option<(Rect, String, Marquee)>,
    sprites: HashMap<String, Live>,
    /// On their way out: from where to take them, and when.
    gone: Vec<(ContainerVisual, Visual, Instant)>,
    turned: bool,
    /// Follows the pointer, so it is not told where to be.
    pub held: Option<String>,
    pub out: Out,
    /// The folder whose opening, closing or switch is running in the compositor.
    start_motion: Option<FolderMotion>,
    /// The folder state last painted into the steady layers.
    start_folder: Option<String>,
    /// The shell should repaint once because a folder motion has settled.
    want_paint: bool,
    /// Other pinned tiles drawn once into one layer and shown blurred behind the strips.
    start_inactive: Option<InactiveTiles>,
    /// The open folder's card in the scrolled part's content coordinates, for the input guard.
    folder_panel: Option<Rect>,
    /// The input guard itself: no visual, no highlight, only closes the open folder when clicked.
    folder_guard: Spot,
    /// The dragged tile above a compositor folder transition, so it stays visible while the
    /// folder folds away mid-drag.
    drag_preview: Layer,
}

impl Page {
    fn new(cx: &Cx, glass: &Glass) -> Result<Page> {
        let c = &cx.gfx.compositor;
        let (root, above) = (c.CreateContainerVisual()?, c.CreateContainerVisual()?);
        let chrome = cx.gfx.layer()?;
        root.Children()?.InsertAtTop(&chrome.visual)?;
        let drag_preview = cx.gfx.layer()?;
        drag_preview.visual.SetIsVisible(false)?;
        glass.content.Children()?.InsertAtTop(&root)?;
        glass.above.Children()?.InsertAtTop(&above)?;
        Ok(Page {
            root,
            above,
            chrome,
            size: Rect::default(),
            body: None,
            hover: None,
            ring: None,
            focus: None,
            caret: None,
            wave: None,
            marquee: None,
            sprites: HashMap::new(),
            gone: vec![],
            turned: false,
            held: None,
            out: Out::default(),
            start_motion: None,
            start_folder: None,
            want_paint: false,
            start_inactive: None,
            folder_panel: None,
            folder_guard: Spot {
                r: Rect::default(),
                act: Act::StartFolder(None),
                alt: Act::StartFolder(None),
                label: smooth_core::i18n::tr("Back").into(),
                detail: String::new(),
                role: Role::Button,
                glow: None,
                value: 0.0,
                tip: None,
                drag: None,
                start: None,
                take: None,
                pic: None,
            },
            drag_preview,
        })
    }

    /// Keep the dragged tile above a folder transition while the drag continues. With no
    /// folder motion the steady body paints the floating tile itself, as before.
    fn sync_drag_preview(&mut self, cx: &Cx) -> Result<()> {
        if self.start_motion.is_none() || cx.st.start_drag.is_none() {
            self.drag_preview.visual.SetIsVisible(false)?;
            return Ok(());
        }
        let (Some(b), Some(drag)) = (&self.body, &cx.st.start_drag) else {
            self.drag_preview.visual.SetIsVisible(false)?;
            return Ok(());
        };
        views::start::paint_drag_preview_layer(&self.drag_preview, cx);
        let cw = views::start::BODY_WIDTH / views::start::COLS as f32;
        let r = rect(b.area.x + drag.body.0 - drag.grab.0, b.area.y - b.scroll + drag.body.1 - drag.grab.1, cw, views::start::TILE);
        let k = cx.scale;
        self.drag_preview.visual.SetOffset(Vector3 { X: (r.x * k).round(), Y: (r.y * k).round(), Z: 0.0 })?;
        let _ = self.root.Children().and_then(|c| c.Remove(&self.drag_preview.visual));
        self.root.Children()?.InsertAtTop(&self.drag_preview.visual)?;
        self.drag_preview.visual.SetIsVisible(true)?;
        Ok(())
    }

    /// Whether clicks and hovers outside the open folder's card must go to the guard.
    /// It stays up during a closing motion until that motion has finished, so background
    /// tiles become interactive only after the closing animation has completed.
    fn folder_guard_active(&self) -> bool {
        self.folder_panel.is_some() || (self.start_motion.is_some() && self.start_folder.is_none())
    }

    fn drop_part(&self, v: &impl Interface) {
        if let Ok(v) = v.cast::<Visual>() {
            let _ = self.root.Children().and_then(|c| c.Remove(&v));
        }
    }

    /// The list that was there fades out under the new one, then goes.
    fn retire(&mut self, cx: &Cx, old: Body) -> Result<()> {
        let out = cx.motion.content_out();
        fade(&old.clip, None, 0.0, out, Duration::ZERO)?;
        self.gone.push((self.root.clone(), old.clip.cast()?, Instant::now() + out));
        Ok(())
    }

    /// `at`: the glass' target in units of the interface. `swap`: another list under the same
    /// chrome, so the list cross-fades and starts at its top, however alike the two lists are.
    fn paint(&mut self, cx: &Cx, glass: &Glass, w: &What, at: Rect, swap: bool) -> Result<()> {
        let k = cx.scale;
        let p = px(at, k);
        if (p.w, p.h) != (self.size.w, self.size.h) {
            self.size = p;
            glass.pin(&self.root, p.w, p.h)?;
            glass.pin(&self.above, p.w, p.h)?;
            // These are as large as the page.
            for f in [self.hover.take(), self.ring.take(), self.focus.take()].into_iter().flatten() {
                self.drop_part(&f.visual);
            }
        }
        let mut out = Out::default();
        self.chrome.paint(at.w, at.h, k, |p| {
            let mut ui = Ui::new(p, cx.st, cx.ctx);
            views::draw(&mut ui, w);
            out = ui.out;
        })?;
        self.out = out;
        self.parts(cx)?;
        self.sprites(cx)?;
        match self.out.body {
            Some((area, total)) => {
                if swap || self.body.as_ref().is_none_or(|b| b.area != area || b.total != total) {
                    // While a Start folder opens or closes, its viewport height changes every frame.
                    // Resizing the existing list keeps its layers instead of making new ones each time.
                    let resize = !swap
                        && matches!(w, What::Start)
                        && (total - area.h).abs() < 0.01
                        && self.body.as_ref().is_some_and(|b| b.area.x == area.x && b.area.y == area.y && b.area.w == area.w && b.limit() == 0.0);
                    if resize {
                        self.body.as_mut().unwrap().resize(cx, area, total)?;
                    } else {
                        // The blurred inactive layer lives inside the old body's scroller.
                        // When the body is rebuilt it goes away with the old list; a new one
                        // is made for the new scroller instead of moving a visual between
                        // discarded containers.
                        self.start_inactive = None;
                        let was = self.body.take();
                        let mut b = Body::new(cx, &self.root, area, total)?;
                        if swap {
                            b.scroll = 0.0;
                            fade(&b.clip, Some(0.0), 1.0, cx.motion.content_in(), Duration::ZERO)?;
                            if let Some(old) = was {
                                self.retire(cx, old)?;
                            }
                        } else if let Some(old) = was {
                            self.drop_part(&old.clip);
                            b.scroll = old.scroll.clamp(0.0, b.limit());
                            glide(&b.scroller, 0.0, -(b.scroll * k).round(), None)?;
                        }
                        // It must be in its place before it is seen for the first time.
                        b.mark(k, None)?;
                        self.body = Some(b);
                    }
                }
                self.body.as_mut().unwrap().paint(cx, w, true)?;
            }
            None => {
                self.start_inactive = None;
                if let Some(b) = self.body.take() {
                    if swap {
                        self.retire(cx, b)?;
                    } else {
                        self.drop_part(&b.clip);
                    }
                }
            }
        }
        if swap {
            // Places have new numbers: no frame may stay on the place it had.
            self.hover(cx, None)?;
            self.focus(cx, w, None)?;
        }
        let folder_view = matches!(w, What::Start) && cx.st.start_folder.is_some() && cx.st.draft(Field::Search).trim().is_empty();
        self.start_folder = if matches!(w, What::Start) { cx.st.start_folder.clone() } else { None };
        self.folder_panel = if folder_view { self.body.as_ref().and_then(|b| b.out.panel) } else { None };
        self.folder_guard.r = rect(0.0, 0.0, at.w, at.h);
        self.paint_start_inactive(cx, w, true)?;
        self.sync_drag_preview(cx)?;
        Ok(())
    }

    /// Keeps the shared layer of inactive content up to date. While a folder is open
    /// the strips leave the top-level tiles and the sections below them out (they only
    /// register places), and this layer sits behind them: painted once, dimmed and blurred
    /// by one compositor effect. With no folder open the layer is hidden and the strips
    /// paint everything.
    fn paint_start_inactive(&mut self, cx: &Cx, w: &What, force: bool) -> Result<()> {
        let active = matches!(w, What::Start) && cx.st.start_folder.is_some() && cx.st.draft(Field::Search).trim().is_empty();
        if !active {
            if let Some(inv) = &self.start_inactive {
                let _ = inv.layer.visual.SetIsVisible(false);
            }
            return Ok(());
        }
        let Some(body) = &self.body else { return Ok(()) };
        let view = body.area.h.max(1.0);
        let scroll = body.scroll;
        let total = body.total.max(1.0);
        let scroller: Visual = body.scroller.cast()?;
        let snap = views::start::snapshot(cx.st, views::start::BODY_WIDTH, cx.st.start_folder.as_deref());
        if snap.top.is_empty() && snap.tail_h <= 0.01 {
            if let Some(inv) = &self.start_inactive {
                let _ = inv.layer.visual.SetIsVisible(false);
            }
            return Ok(());
        }
        let k = cx.scale;
        let sigma = views::start::OTHER_TILES_BLUR * k;
        let view_px = view * k;
        let total_px = total * k;
        let content_total = total.max(snap.pins_height + snap.tail_h);
        // Keep only the viewport plus a generous margin around it in the layer. Scrolling
        // inside that window only moves the scroller; scrolling farther repaints a new
        // window, so a long Recent / All apps tail never bloats the blur surface.
        const MARGIN: f32 = 160.0;
        if !force {
            if let Some(inv) = &self.start_inactive {
                if inv.region_top <= scroll + 0.01
                    && inv.region_bottom >= scroll + view - 0.01
                    && (inv.view_px - view_px).abs() < 0.01
                    && (inv.total_px - total_px).abs() < 0.01
                {
                    return Ok(());
                }
            }
        }
        let prev_scroll = self.start_inactive.as_ref().map_or(scroll, |i| i.scroll);
        let lo = prev_scroll.min(scroll);
        let hi = prev_scroll.max(scroll);
        let top_limit = (content_total - view).max(0.0);
        let region_top = (lo - MARGIN).clamp(0.0, top_limit.min(lo));
        let region_bottom = (hi + view + MARGIN).min(content_total).max((region_top + view).min(content_total)).max(region_top + 1.0);
        let height = (region_bottom - region_top).max(1.0);
        let dims = (((views::start::BODY_WIDTH * k).ceil().max(1.0)) as i32, ((height * k).ceil().max(1.0)) as i32);
        let origin_px = (region_top * k).round() as i32;
        if let Some(inv) = self.start_inactive.as_mut() {
            views::start::paint_inactive_tiles(&inv.layer, cx, &snap.top, snap.pins_height, snap.tail_h, region_top, height);
            if inv.dims != dims {
                inv.effect = smooth_compose::effect::blur_brush(&cx.gfx.compositor, inv.layer.brush(), sigma)?;
                inv.dims = dims;
                inv.mask = false;
            }
            inv.layer.visual.SetOffset(Vector3 { X: 0.0, Y: origin_px as f32, Z: 0.0 })?;
            if !inv.mask || inv.mask_origin_px != origin_px || (inv.view_px - view_px).abs() > 0.01 || (inv.total_px - total_px).abs() > 0.01 {
                soft_edges_effect(cx.gfx, &inv.layer.visual, &inv.effect, &scroller, origin_px as f32, view_px, total_px, 26.0 * k)?;
                inv.mask_origin_px = origin_px;
                inv.view_px = view_px;
                inv.total_px = total_px;
                inv.mask = true;
            }
            inv.layer.visual.SetOpacity(1.0 - views::start::OTHER_TILES_DIM)?;
            inv.layer.visual.SetIsVisible(true)?;
            inv.region_top = region_top;
            inv.region_bottom = region_bottom;
            inv.scroll = scroll;
        } else {
            let layer = cx.gfx.layer()?;
            views::start::paint_inactive_tiles(&layer, cx, &snap.top, snap.pins_height, snap.tail_h, region_top, height);
            let effect = smooth_compose::effect::blur_brush(&cx.gfx.compositor, layer.brush(), sigma)?;
            layer.visual.SetOffset(Vector3 { X: 0.0, Y: origin_px as f32, Z: 0.0 })?;
            soft_edges_effect(cx.gfx, &layer.visual, &effect, &scroller, origin_px as f32, view_px, total_px, 26.0 * k)?;
            layer.visual.SetOpacity(1.0 - views::start::OTHER_TILES_DIM)?;
            layer.visual.SetIsVisible(true)?;
            self.body.as_ref().unwrap().scroller.Children()?.InsertAtBottom(&layer.visual)?;
            self.start_inactive = Some(InactiveTiles {
                layer,
                effect,
                dims,
                region_top,
                region_bottom,
                scroll,
                view_px,
                total_px,
                mask_origin_px: origin_px,
                mask: true,
            });
        }
        Ok(())
    }

    fn parts(&mut self, cx: &Cx) -> Result<()> {
        let (k, pal, kids) = (cx.scale, &cx.st.pal, self.root.Children()?);
        let area = (self.size.w, self.size.h);
        match self.out.ring {
            Some((r, q)) => {
                if self.ring.is_none() {
                    let f = Frame::new(cx.gfx, area, (2.0 * k).round(), pal.accent)?;
                    kids.InsertAtTop(&f.visual)?;
                    self.ring = Some(f);
                }
                self.ring.as_ref().unwrap().go(px(r, k), q * k, cx.motion.follow(), Duration::ZERO)?;
            }
            None => {
                if let Some(f) = self.ring.take() {
                    self.drop_part(&f.visual);
                }
            }
        }
        match self.out.wave {
            Some((r, c)) => {
                let r = px(r, k);
                match &mut self.wave {
                    Some((at, col, w)) if *at == r => {
                        if *col != c {
                            *col = c;
                            w.color(cx.gfx, c)?;
                        }
                    }
                    _ => {
                        if let Some(w) = self.wave.take() {
                            self.drop_part(&w.2.visual);
                        }
                        let w = Wave::new(cx.gfx, r, c)?;
                        kids.InsertAtTop(&w.visual)?;
                        self.wave = Some((r, c, w));
                    }
                }
            }
            None => {
                if let Some(w) = self.wave.take() {
                    self.drop_part(&w.2.visual);
                }
            }
        }
        match self.out.marquee.clone() {
            Some((r, t, s)) => {
                let r = px(r, k);
                if self.marquee.as_ref().is_none_or(|m| m.0 != r || m.1 != t) {
                    if let Some(m) = self.marquee.take() {
                        self.drop_part(&m.2.visual);
                    }
                    let m = Marquee::new(cx.gfx, r, k, &t, s)?;
                    kids.InsertAtTop(&m.visual)?;
                    self.marquee = Some((r, t, m));
                }
            }
            None => {
                if let Some(m) = self.marquee.take() {
                    self.drop_part(&m.2.visual);
                }
            }
        }
        match self.out.caret {
            Some(r) => {
                if self.caret.is_none() {
                    let c = Caret::new(cx.gfx, pal.accent)?;
                    kids.InsertAtTop(&c.visual)?;
                    self.caret = Some(c);
                }
                self.caret.as_ref().unwrap().place(px(r, k))?;
            }
            None => {
                if let Some(c) = self.caret.take() {
                    self.drop_part(&c.visual);
                }
            }
        }
        Ok(())
    }

    /// Match the sprites on screen with the ones the view declared: move, change, add, remove.
    fn sprites(&mut self, cx: &Cx) -> Result<()> {
        let k = cx.scale;
        let kids = self.above.Children()?;
        let list = std::mem::take(&mut self.out.sprites);
        let first = self.sprites.is_empty();
        let mut old = std::mem::take(&mut self.sprites);
        for s in &list {
            let r = px(s.r, k);
            let was = old.remove(&s.key);
            let fresh = was.is_none();
            let mut live = was.unwrap_or(Live { sprite: s.clone(), pic: None, dot: None });
            let q = r.h / 2.0;
            match &s.draw {
                Drawn::Dot(col) => {
                    if live.dot.is_none() {
                        let f = Frame::new(cx.gfx, (self.size.w * 4.0, self.size.h * 2.0), 0.0, *col)?;
                        kids.InsertAtBottom(&f.visual)?;
                        live.dot = Some(f);
                    }
                    let d = live.dot.as_ref().unwrap();
                    if live.sprite.draw != s.draw {
                        d.color(cx.gfx, *col)?;
                    }
                    d.go(r, q, cx.motion.follow(), cx.motion.content_in())?;
                }
                _ => {
                    let changed = live.sprite.draw != s.draw || live.sprite.r.w != s.r.w;
                    if live.pic.is_none() {
                        let (holder, l) = (cx.gfx.compositor.CreateContainerVisual()?, cx.gfx.layer()?);
                        holder.Children()?.InsertAtTop(&l.visual)?;
                        kids.InsertAtTop(&holder)?;
                        live.pic = Some((holder, l));
                    }
                    let (holder, l) = live.pic.as_ref().unwrap();
                    if fresh || changed || l.stale() {
                        // Twice the pixels where the picture may grow.
                        let more = if s.magnify { 2.0 } else { 1.0 };
                        l.paint(s.r.w, s.r.h, k * more, |p| {
                            let a = p.area();
                            draw_sprite(p, &cx.st.pal, &s.draw, a)
                        })?;
                        l.stretch()?;
                        l.visual.SetSize(Vector2 { X: r.w, Y: r.h })?;
                        holder.SetSize(Vector2 { X: r.w, Y: r.h })?;
                    }
                    if fresh {
                        // It stands on the edge of the screen; the mark turns around its middle.
                        let ground = if s.draw == Drawn::Mark { r.h / 2.0 } else { self.ground(cx, r.h) };
                        l.visual.SetCenterPoint(Vector3 { X: r.w / 2.0, Y: ground, Z: 0.0 })?;
                    }
                    if fresh && s.magnify {
                        holder.SetCenterPoint(Vector3 { X: r.w / 2.0, Y: self.ground(cx, r.h), Z: 0.0 })?;
                        if cx.st.cfg.bar.magnify && !cx.motion.reduced {
                            cx.lens.attach(&holder.cast()?, 92.0 * k, GROWTH)?;
                        }
                    }
                    if self.held.as_deref() != Some(&s.key) {
                        glide(holder, r.x, r.y, cx.motion.follow().filter(|_| !fresh))?;
                    }
                    if fresh && !first {
                        fade(holder, Some(0.0), 1.0, cx.motion.content_in(), Duration::ZERO)?;
                        scale(&l.visual, Some(0.35), 1.0, cx.motion.bounce(), Duration::ZERO)?;
                    }
                }
            }
            live.sprite = s.clone();
            self.sprites.insert(s.key.clone(), live);
        }
        let out = cx.motion.popover();
        for (_, l) in old {
            let v: Visual = match (&l.pic, &l.dot) {
                (Some((holder, l)), _) => {
                    zoom(&l.visual, None, 0.4, out)?;
                    holder.cast()?
                }
                (_, Some(d)) => d.visual.cast()?,
                _ => continue,
            };
            fade(&v, None, 0.0, out, Duration::ZERO)?;
            self.gone.push((self.above.clone(), v, Instant::now() + out));
        }
        self.out.sprites = list;
        Ok(())
    }
    /// Put a held sprite under the pointer.
    pub fn carry(&self, key: &str, x: f32, k: f32) -> Result<()> {
        if let Some((l, s)) = self.sprites.get(key).and_then(|l| Some((l.pic.as_ref()?, &l.sprite))) {
            glide(&l.0, ((x - s.r.w / 2.0) * k).round(), (s.r.y * k).round(), None)?;
        }
        Ok(())
    }

    /// The side of a picture that is towards the edge of the screen.
    fn ground(&self, cx: &Cx, h: f32) -> f32 {
        if cx.st.cfg.bar.edge == Edge::Bottom {
            h
        } else {
            0.0
        }
    }
    /// Let a picture feel what happened to it.
    pub fn poke(&self, cx: &Cx, key: &str, p: Poke) -> Result<()> {
        let Some((_, l)) = self.sprites.get(key).and_then(|l| l.pic.as_ref()) else { return Ok(()) };
        let up = if cx.st.cfg.bar.edge == Edge::Bottom { cx.scale } else { -cx.scale };
        let v: Visual = l.visual.cast()?;
        match p {
            _ if cx.motion.reduced => Ok(()),
            Poke::Down => scale(&v, None, 0.8, cx.motion.feedback(), Duration::ZERO),
            Poke::Up => scale(&v, None, 1.0, cx.motion.bounce(), Duration::ZERO),
            Poke::Hop(_) if cx.motion.hop().is_zero() => scale(&v, None, 1.0, cx.motion.bounce(), Duration::ZERO),
            // A smaller hop takes less time.
            Poke::Hop(high) => play::hop(&v, high * up, cx.motion.hop().mul_f32((high / LEAP).sqrt().min(1.0))),
            Poke::Dip => play::dip(&v, 7.0 * up, cx.motion.bounce()),
        }
    }
    /// The pictures come out one after another, starting at the pointer. `x` is where that is on the page.
    pub fn emerge(&self, cx: &Cx, x: f32, after: Duration) -> Result<()> {
        let down = if cx.st.cfg.bar.edge == Edge::Bottom { 30.0 } else { -30.0 } * cx.scale;
        for l in self.sprites.values().filter(|l| l.sprite.magnify) {
            let Some((_, p)) = &l.pic else { continue };
            let far = (l.sprite.r.cx() - x).abs();
            let after = after + cx.motion.wave(far * 2.2);
            let on = cx.motion.emerge((1.0 - far / 400.0).max(0.0));
            go(&p.visual, h!("Offset.Y"), on.map(|_| down), 0.0, on, after)?;
            scale(&p.visual, on.map(|_| 0.3), 1.0, on, after)?;
        }
        Ok(())
    }
    /// The mark lies on its side while Start is open.
    pub fn turn(&mut self, cx: &Cx, on: bool) -> Result<()> {
        if std::mem::replace(&mut self.turned, on) == on {
            return Ok(());
        }
        match self.sprites.values().find(|l| l.sprite.draw == Drawn::Mark).and_then(|l| l.pic.as_ref()) {
            Some((_, l)) => go(&l.visual, h!("RotationAngleInDegrees"), None, if on { 90.0 } else { 0.0 }, cx.motion.panel(), Duration::ZERO),
            None => Ok(()),
        }
    }

    /// A place gives way under the finger and lights up from there; `None` when it is let go.
    pub fn press(&mut self, cx: &Cx, p: Place, at: Option<(f32, f32)>) -> Result<()> {
        let k = cx.scale;
        let frame = match p {
            Place::Guard => return Ok(()),
            Place::Chrome(_) => self.hover.as_ref(),
            Place::Body(_) => self.body.as_ref().map(|b| &b.hover),
        };
        if let Some(f) = frame {
            let (by, on) = if at.is_some() { (2.0 * k, cx.motion.feedback()) } else { (0.0, cx.motion.bounce()) };
            f.squeeze(by, on)?;
        }
        let time = cx.motion.bloom();
        let Some(((x, y), (r, q))) = at.zip(self.spot(p).and_then(|s| Some((s.r, s.glow?)))).filter(|_| !time.is_zero()) else { return Ok(()) };
        let c = cx.st.pal.glow;
        let light = c.alpha((c.a * 3.2).min(0.5));
        // Above what is painted, below what moves.
        let (host, above, x, y): (_, Visual, _, _) = match (p, &self.body) {
            (Place::Body(_), Some(b)) => (b.scroller.clone(), b.hover.visual.cast()?, x - b.area.x, y - b.area.y + b.scroll),
            _ => (self.root.clone(), self.chrome.visual.cast()?, x, y),
        };
        let v = play::bloom(cx.gfx, px(r, k), q * k, (x * k, y * k), light, time)?;
        host.Children()?.InsertAbove(&v, &above)?;
        self.gone.push((host, v.cast()?, Instant::now() + time));
        Ok(())
    }

    pub fn levels(&self, v: &[f32; 5], time: Duration) {
        if let Some(w) = &self.wave {
            let _ = w.2.set(v, time);
        }
    }
    pub fn has_wave(&self) -> bool {
        self.wave.is_some()
    }

    /// What is at a point of the page. Later spots lie on top of earlier ones.
    pub fn hit(&self, x: f32, y: f32) -> Option<Place> {
        let guarded = self.folder_guard_active();
        if let Some(b) = self.body.as_ref().filter(|b| b.area.contains(x, y)) {
            let (bx, by) = (x - b.area.x, y - b.area.y + b.scroll);
            if guarded && !self.folder_panel.is_some_and(|r| r.contains(bx, by)) {
                return Some(Place::Guard);
            }
            return b.out.spots.iter().rposition(|s| s.r.contains(bx, by)).map(Place::Body);
        }
        if guarded {
            return Some(Place::Guard);
        }
        self.out.spots.iter().rposition(|s| s.r.contains(x, y)).map(Place::Chrome)
    }
    pub fn spot(&self, p: Place) -> Option<&Spot> {
        match p {
            Place::Chrome(i) => self.out.spots.get(i),
            Place::Body(i) => self.body.as_ref()?.out.spots.get(i),
            Place::Guard => Some(&self.folder_guard),
        }
    }
    /// Where a spot is on the page, scrolling included.
    pub fn place(&self, p: Place) -> Option<Rect> {
        let r = self.spot(p)?.r;
        Some(match (p, &self.body) {
            (Place::Body(_), Some(b)) => r.offset(b.area.x, b.area.y - b.scroll),
            _ => r,
        })
    }
    /// Whether something in the scrolled part can be seen.
    pub fn in_view(&self, r: Rect) -> bool {
        self.body.as_ref().is_none_or(|b| r.bottom() > b.area.y + 2.0 && r.y < b.area.bottom() - 2.0)
    }
    /// All places in reading order: what is above the scrolled part, the part itself, the rest.
    pub fn order(&self) -> Vec<Place> {
        let chrome = (0..self.out.spots.len()).map(Place::Chrome);
        let Some(b) = &self.body else { return chrome.collect() };
        let (top, bottom): (Vec<_>, Vec<_>) = chrome.partition(|p| matches!(p, Place::Chrome(i) if self.out.spots[*i].r.y < b.area.y));
        top.into_iter().chain((0..b.out.spots.len()).map(Place::Body)).chain(bottom).collect()
    }
    /// The place of a field's text on the page and the size of its letters.
    pub fn edit(&self, f: Field) -> Option<(Rect, f32)> {
        let find = |o: &Out| o.edits.iter().find(|e| e.0 == f).map(|e| (e.1, e.2));
        find(&self.out).or_else(|| {
            let b = self.body.as_ref()?;
            find(&b.out).map(|(r, s)| (r.offset(b.area.x, b.area.y - b.scroll), s))
        })
    }
    /// The caret on the page, for input methods.
    pub fn caret(&self) -> Option<Rect> {
        self.out.caret.or_else(|| {
            let b = self.body.as_ref()?;
            b.out.caret.map(|r| r.offset(b.area.x, b.area.y - b.scroll))
        })
    }
    /// A point of the page in the scrolled body's content coordinates.
    pub fn body_point(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let b = self.body.as_ref()?;
        Some((x - b.area.x, y - b.area.y + b.scroll))
    }
    /// Width of the scrolled body, in interface units.
    pub fn body_width(&self) -> Option<f32> {
        Some(self.body.as_ref()?.area.w)
    }
    /// The visible viewport of the scrolled body, in page coordinates.
    pub fn body_visible(&self) -> Option<Rect> {
        Some(self.body.as_ref()?.area)
    }

    pub fn hover(&mut self, cx: &Cx, p: Option<Place>) -> Result<()> {
        let k = cx.scale;
        let glow = p.and_then(|p| self.spot(p).and_then(|s| Some((p, s.r, s.glow?))));
        let (time, spring) = (cx.motion.content_in().mul_f32(0.6), cx.motion.feedback());
        // Within a list the highlight slides, across the page it does not.
        let near = |f: &Frame, r: Rect| {
            spring.filter(|_| {
                f.at().is_some_and(|a| (a.w - r.w).abs() < 1.0 && (a.cx() - r.cx()).abs().min((a.cy() - r.cy()).abs()) < 1.0 && (a.cx() - r.cx()).hypot(a.cy() - r.cy()) < r.w.max(r.h) * 1.6)
            })
        };
        let mut done = [false; 2];
        match glow {
            Some((Place::Chrome(_), r, q)) => {
                if self.hover.is_none() {
                    let f = Frame::new(cx.gfx, (self.size.w, self.size.h), 0.0, cx.st.pal.glow)?;
                    self.root.Children()?.InsertAbove(&f.visual, &self.chrome.visual)?;
                    self.hover = Some(f);
                }
                let f = self.hover.as_ref().unwrap();
                let r = px(r, k);
                f.go(r, q * k, near(f, r), time)?;
                done[0] = true;
            }
            Some((Place::Body(_), r, q)) => {
                if let Some(b) = &self.body {
                    let r = px(r, k);
                    b.hover.go(r, q * k, near(&b.hover, r), time)?;
                    done[1] = true;
                }
            }
            Some((Place::Guard, _, _)) | None => {}
        }
        if let Some(f) = self.hover.as_ref().filter(|_| !done[0]) {
            f.hide(time)?;
        }
        if let Some(b) = self.body.as_ref().filter(|_| !done[1]) {
            b.hover.hide(time)?;
        }
        Ok(())
    }

    /// The frame that shows where the keyboard is.
    pub fn focus(&mut self, cx: &Cx, w: &What, p: Option<Place>) -> Result<()> {
        if let Some(f) = &self.focus {
            f.hide(Duration::ZERO)?;
        }
        if let Some(f) = self.body.as_ref().and_then(|b| b.focus.as_ref()) {
            f.hide(Duration::ZERO)?;
        }
        let Some((p, r, q)) = p.and_then(|p| self.spot(p).map(|s| (p, s.r, s.glow.unwrap_or(10.0)))) else { return Ok(()) };
        let k = cx.scale;
        let make = |w: f32, h: f32| Frame::new(cx.gfx, (w, h), (2.0 * k).round(), cx.st.pal.text);
        match p {
            Place::Guard => Ok(()),
            Place::Chrome(_) => {
                if self.focus.is_none() {
                    let f = make(self.size.w, self.size.h)?;
                    self.root.Children()?.InsertAtTop(&f.visual)?;
                    self.focus = Some(f);
                }
                self.focus.as_ref().unwrap().go(px(r, k), q * k, None, Duration::ZERO)
            }
            Place::Body(_) => {
                let shown = {
                    let Some(b) = &mut self.body else { return Ok(()) };
                    if b.focus.is_none() {
                        let f = make(b.area.w * k, b.total * k)?;
                        b.scroller.Children()?.InsertAtTop(&f.visual)?;
                        b.focus = Some(f);
                    }
                    b.focus.as_ref().unwrap().go(px(r, k), q * k, None, Duration::ZERO)?;
                    b.show(cx, w, r)?
                };
                let _ = shown;
                self.paint_start_inactive(cx, w, false)
            }
        }
    }

    /// Bring what is selected in the scrolled part into view.
    pub fn reveal(&mut self, cx: &Cx, w: &What) -> Result<()> {
        let scrolled = match self.body.as_mut().and_then(|b| Some((b.out.ring?.0, b))) {
            Some((r, b)) => b.show(cx, w, r).map(|_| true)?,
            None => false,
        };
        if scrolled {
            self.paint_start_inactive(cx, w, false)?;
        }
        Ok(())
    }
    /// Returns whether there was anything to scroll. The pointer may be anywhere on the page.
    pub fn scroll(&mut self, cx: &Cx, w: &What, by: f32) -> Result<bool> {
        // A folder transition owns the grid for the moment; scrolling resumes after it.
        if self.start_motion.is_some() {
            return Ok(false);
        }
        let spring = cx.motion.follow().map(|s| Spring::new(s.omega, 1.0));
        let moved = match self.body.as_mut().filter(|b| b.limit() > 0.0) {
            Some(b) => {
                let before = b.scroll;
                b.go(cx, w, b.scroll + by, spring)?;
                b.scroll != before
            }
            None => false,
        };
        if moved {
            self.paint_start_inactive(cx, w, false)?;
        }
        Ok(moved)
    }

    fn leave(&self, time: Duration) -> Result<()> {
        fade(&self.root, None, 0.0, time, Duration::ZERO)?;
        fade(&self.above, None, 0.0, time, Duration::ZERO)
    }
    fn remove(&self, glass: &Glass) {
        let _ = glass.content.Children().and_then(|c| c.Remove(&self.root));
        let _ = glass.above.Children().and_then(|c| c.Remove(&self.above));
    }
    fn tick(&mut self, now: Instant) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        if let Some(m) = &self.start_motion {
            if now >= m.finish_at() {
                let m = self.start_motion.take().unwrap();
                let (root, _state) = m.into_parts();
                let _ = self.root.Children().and_then(|c| c.Remove(&root));
                let _ = self.drag_preview.visual.SetIsVisible(false);
                self.show_steady();
                self.want_paint = true;
            } else {
                next = Some(m.finish_at());
            }
        }
        // Touching the compositor without need would wake this thread again, forever.
        self.gone.retain(|(host, v, t)| {
            if now >= *t {
                let _ = host.Children().and_then(|c| c.Remove(v));
            }
            now < *t
        });
        self.gone.iter().map(|g| g.2).min().into_iter().chain(next).min()
    }

    /// Keep the steady layers painted at the target in place but out of sight while
    /// the local folder motion runs.
    fn hide_steady(&self) {
        let _ = self.chrome.visual.SetIsVisible(false);
        if let Some(b) = &self.body {
            let _ = b.clip.SetIsVisible(false);
        }
        if let Some(inv) = &self.start_inactive {
            let _ = inv.layer.visual.SetIsVisible(false);
        }
    }

    fn show_steady(&self) {
        let _ = self.chrome.visual.SetIsVisible(true);
        if let Some(b) = &self.body {
            let _ = b.clip.SetIsVisible(true);
        }
    }

    fn take_paint_request(&mut self) -> bool {
        std::mem::take(&mut self.want_paint)
    }
}

pub struct Surface {
    pub what: What,
    key: views::Key,
    /// The list under the chrome changed since anyone asked: places have new numbers.
    pub swapped: bool,
    pub glass: Glass,
    pub page: Page,
    old: Vec<(Page, Instant)>,
    /// Where it is or is heading, in units of the interface.
    pub rect: Rect,
}

impl Surface {
    /// `anchor`: the point that stays while the glass grows.
    pub fn new(cx: &Cx, style: &GlassStyle, overlay: (f32, f32), what: &What, r: Rect, anchor: (f32, f32)) -> Result<Surface> {
        let glass = Glass::new(cx.gfx, overlay)?;
        if matches!(what, What::Menu(_)) {
            glass.over()?;
        }
        glass.style(style, &cx.st.pal)?;
        glass.set_anchor(anchor.0, anchor.1)?;
        let mut s = Surface { what: what.clone(), key: views::key(cx.st, what), swapped: false, page: Page::new(cx, &glass)?, glass, old: vec![], rect: r };
        s.glass.move_to(s.shape(cx, r), None)?;
        s.page.paint(cx, &s.glass, what, r, false)?;
        Ok(s)
    }
    fn shape(&self, cx: &Cx, r: Rect) -> Shape {
        Shape { rect: px(r, cx.scale), radius: views::radius(&self.what, r.h) * cx.scale }
    }
    /// Show `what` at `r`. Paints only when `dirty` touches what is shown.
    pub fn update(&mut self, cx: &Cx, what: &What, r: Rect, dirty: u32, spring: Option<Spring>) -> Result<()> {
        let key = views::key(cx.st, what);
        let mut change = views::change(&self.key, &key);
        let other = self.what != *what;
        if change == views::Change::InPlace && other && !views::flows(&self.what, what) {
            change = views::Change::Page;
        }
        // Opening, closing or switching a folder inside Start is a local motion of the
        // folder and the pinned grid, not a transition of the whole page.
        if matches!(what, What::Start) && matches!(self.what, What::Start) && change == views::Change::Content {
            return self.update_start_folder(cx, what, r, spring);
        }
        // While that motion runs, other paint requests wait for its settlement; the
        // steady state is painted once with every change after it settles.
        if matches!(what, What::Start) && self.page.start_motion.is_some() && change != views::Change::Page {
            self.key = key;
            self.what = what.clone();
            self.rect = r;
            self.page.sync_drag_preview(cx)?;
            return self.glass.move_to(self.shape(cx, r), spring);
        }
        self.key = key;
        self.what = what.clone();
        let sized = (px(r, cx.scale).w, px(r, cx.scale).h) != (self.page.size.w, self.page.size.h);
        if change == views::Change::Content {
            // The chrome is painted again where it stands; only the list cross-fades.
            self.swapped = true;
            self.page.paint(cx, &self.glass, what, r, true)?;
        } else if change == views::Change::Page {
            let ring = self.page.ring.as_ref().and_then(|f| f.at());
            let mut next = Page::new(cx, &self.glass)?;
            // The selection frame crosses over from the old page.
            if let Some(at) = ring {
                let f = Frame::new(cx.gfx, (px(r, cx.scale).w, px(r, cx.scale).h), (2.0 * cx.scale).round(), cx.st.pal.accent)?;
                f.go(at, 12.0 * cx.scale, None, Duration::ZERO)?;
                next.root.Children()?.InsertAtTop(&f.visual)?;
                next.size = px(r, cx.scale);
                self.glass.pin(&next.root, next.size.w, next.size.h)?;
                self.glass.pin(&next.above, next.size.w, next.size.h)?;
                next.ring = Some(f);
            }
            next.paint(cx, &self.glass, what, r, false)?;
            let (out, into) = (cx.motion.content_out(), cx.motion.content_in());
            if !into.is_zero() {
                let (ax, ay) = self.glass.anchor();
                for v in [&next.root, &next.above] {
                    fade(v, Some(0.0), 1.0, into, out.mul_f32(0.5))?;
                    // It opens up together with the glass.
                    v.SetCenterPoint(Vector3 { X: next.size.w * ax, Y: next.size.h * ay, Z: 0.0 })?;
                    zoom(v, Some(0.95), 1.0, into * 3)?;
                }
            }
            let was = std::mem::replace(&mut self.page, next);
            was.leave(out)?;
            self.old.push((was, Instant::now() + out));
        } else if sized || other || dirty & views::topics(what) != 0 {
            self.page.paint(cx, &self.glass, what, r, false)?;
        }
        self.rect = r;
        self.glass.move_to(self.shape(cx, r), spring)
    }
    /// Whether a folder opening/closing motion is running on this surface.
    pub fn start_motion_active(&self) -> bool {
        self.page.start_motion.is_some()
    }

    pub(crate) fn take_paint_request(&mut self) -> bool {
        self.page.take_paint_request()
    }

    /// The local Start folder transition. The steady target page is painted once (it
    /// gives the new places and the layer to show when the motion ends), then hidden
    /// while the compositor moves the folder card, its content and the pinned tiles.
    fn update_start_folder(&mut self, cx: &Cx, what: &What, r: Rect, spring: Option<Spring>) -> Result<()> {
        let now = Instant::now();
        let new_folder = cx.st.start_folder.clone();
        let old_key_folder = if self.key.content.is_empty() { None } else { Some(self.key.content.clone()) };
        let (old_folder, prev_state, prev_root) = match self.page.start_motion.take() {
            Some(m) => {
                let (root, state) = m.into_parts();
                (state.target_folder(), Some(state), Some(root))
            }
            None => (self.page.start_folder.clone().or(old_key_folder), None, None),
        };
        if let Some(root) = prev_root {
            let _ = self.page.root.Children().and_then(|c| c.Remove(&root));
        }
        let old_view = self.page.body.as_ref().map_or(0.0, |b| b.area.h);
        let old_snapshot = views::start::snapshot_for_motion(cx.st, views::start::BODY_WIDTH, old_folder.as_deref());
        let new_snapshot = views::start::snapshot_for_motion(cx.st, views::start::BODY_WIDTH, new_folder.as_deref());
        self.key = views::key(cx.st, what);
        self.what = what.clone();
        self.swapped = true;
        self.page.paint(cx, &self.glass, what, r, false)?;
        self.rect = r;
        let (scroll, new_view) = self.page.body.as_ref().map_or((0.0, 0.0), |b| (b.scroll, b.area.h));
        let geo = if new_folder.is_some() { cx.motion.panel() } else { cx.motion.retreat() };
        if let Some(geo) = geo {
            let pitch = (self.page.size.w, self.page.size.h);
            let motion = FolderMotion::build(cx, &self.page.root, &self.glass, pitch, &old_snapshot, &new_snapshot, old_folder.as_deref(), new_folder.as_deref(), scroll, old_view.max(new_view), prev_state, geo, now)?;
            self.page.hide_steady();
            self.page.start_motion = Some(motion);
        } else {
            self.page.show_steady();
        }
        self.page.sync_drag_preview(cx)?;
        self.page.start_folder = new_folder;
        let _ = self.page.hover(cx, None);
        let _ = self.page.focus(cx, what, None);
        self.glass.move_to(self.shape(cx, r), spring)
    }

    /// Colours or sizes changed: start over, without a transition.
    pub fn redo(&mut self, cx: &Cx, style: &GlassStyle) -> Result<()> {
        self.glass.style(style, &cx.st.pal)?;
        for (p, _) in self.old.drain(..) {
            p.remove(&self.glass);
        }
        let mut next = Page::new(cx, &self.glass)?;
        next.paint(cx, &self.glass, &self.what, self.rect, false)?;
        if let (Some(b), Some(old)) = (&mut next.body, &self.page.body) {
            b.resume(cx, &self.what, old.scroll)?;
        }
        std::mem::replace(&mut self.page, next).remove(&self.glass);
        Ok(())
    }
    /// A point of the overlay as a point of the page, if it is on this glass.
    pub fn local(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        self.rect.contains(x, y).then_some((x - self.rect.x, y - self.rect.y))
    }
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        let glass = &self.glass;
        self.old.retain(|(p, t)| {
            if now >= *t {
                p.remove(glass);
            }
            now < *t
        });
        let a = self.glass.tick(now).ok().flatten();
        let b = self.page.tick(now);
        self.old.iter().map(|o| o.1).chain(a).chain(b).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strips_meet_without_sharing_a_pixel() {
        for screen in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 3.0] {
            for size in [0.88, 1.0, 1.14, 1.3] {
                let k: f32 = screen * size;
                for i in 0..20 {
                    let (y, h) = strip(i, 1e5, k);
                    let next = strip(i + 1, 1e5, k).0;
                    assert_eq!((y * k).round() + (h * k).ceil(), (next * k).round(), "strip {i} at {k}");
                    assert!(((y * k) - (y * k).round()).abs() < 0.01);
                }
            }
        }
    }
}
