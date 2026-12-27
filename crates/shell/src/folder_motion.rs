//! The local opening and closing motion of a pinned folder in Start.
//!
//! The stock shell moves panels, pages and hover frames with compositor springs while
//! Rust paints content only when it changes. A folder sits inside Start, so its motion
//! is built from the same pieces without turning the whole menu into a new page:
//!
//! * the search row, the footer and the body viewport stay in place (or ride the
//!   glass edge when the outer menu really has to grow) by expressions over the
//!   glass shape that the compositor already animates;
//! * every pinned tile is its own painted layer whose offset and opacity are spring
//!   scalars, so neighbouring rows slide aside and the other tiles dim to 70%;
//! * the folder card is painted as vector rounded rectangles whose geometry springs
//!   from the clicked tile to the panel, while its contents live in a layer clipped
//!   by the same animated rectangle and fade in as the card opens;
//! * every value uses the same stock spring (`Motion::panel()` when a folder is
//!   opening, `Motion::retreat()` when it is folding away), so speed, style, calm
//!   mode and reduced motion apply to the whole transition together.
//!
//! Rust does not tick any of this. `Animated` mirrors keep the spring state so a
//! second click can retarget every scalar from where it is and how fast it moves,
//! and `FolderMotion::finish_at` tells the shell when to drop the temporary layers
//! and show the steady painting again.
use crate::surface::Cx;
use crate::views::start::{self, FrameSnapshot, PanelGeom, Tile, TileKind, OTHER_TILES_BLUR, OTHER_TILES_DIM};
use smooth_compose::glass::{put, single, span, ui_color};
use smooth_compose::{Glass, Layer};
use smooth_core::{rect, Rect};
use smooth_motion::{Animated, Spring};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::UI::Composition::*;
use windows_numerics::{Vector2, Vector3};

const CARD_RADIUS: f32 = 19.0;

struct TileAnim {
    x: Animated,
    y: Animated,
    opacity: Animated,
}

struct CardAnim {
    x: Animated,
    y: Animated,
    w: Animated,
    h: Animated,
    bg: Animated,
}

struct ContentAnim {
    folder: smooth_core::config::StartFolder,
    panel: PanelGeom,
    opacity: Animated,
}

/// Everything that keeps moving across a retarget, in interface units (opacity 0..1).
pub(crate) struct MotionState {
    target_folder: Option<String>,
    tiles: HashMap<String, TileAnim>,
    meta: HashMap<String, Tile>,
    card: Option<CardAnim>,
    content: Option<ContentAnim>,
    fading: Vec<ContentAnim>,
    tail_y: Animated,
    /// Opacity of the pinned tiles and the sections below them (0.70 while a folder is open).
    tail_opacity: Animated,
    /// Blur radius of the inactive pinned tiles and tail sections (0 when no folder is open).
    blur: Animated,
}

/// The temporary compositor visuals of one folder transition.
pub(crate) struct FolderMotion {
    root: ContainerVisual,
    state: MotionState,
    finish_at: Instant,
}

/// The spring state of one scalar on its way to the target.
#[derive(Clone, Copy)]
struct Driven {
    from: f32,
    vel: f32,
    to: f32,
    spring: Option<Spring>,
}

fn prep(a: &mut Animated, target: f32, spring: Option<Spring>, now: Instant) -> Driven {
    let (from, _) = a.at(now);
    let vel = a.go(now, target, spring);
    let s = if a.settled(now) { None } else { spring };
    Driven { from, vel, to: target, spring: s }
}

/// Start a compositor spring for `value * k * sign + offset * k`, starting at the
/// current value and velocity of `d`.
fn apply(d: &Driven, obj: &impl Interface, prop: &HSTRING, k: f32, offset: f32, sign: f32) -> Result<()> {
    let to = (d.to * sign + offset) * k;
    let Some(s) = d.spring else {
        return put(obj, prop, to);
    };
    let from = (d.from * sign + offset) * k;
    let vel = d.vel * sign * k;
    if (from - to).abs() < 0.01 && vel.abs() < 0.5 {
        return put(obj, prop, to);
    }
    let o: CompositionObject = obj.cast()?;
    let c = o.Compositor()?;
    let a = c.CreateSpringScalarAnimation()?;
    a.SetDampingRatio(s.zeta)?;
    a.SetPeriod(span(s.period()))?;
    a.SetInitialValue(&single(from)?)?;
    a.SetInitialVelocity(vel)?;
    a.SetFinalValue(&single(to)?)?;
    o.StartAnimation(prop, &a)
}

fn folder_tile_key(id: &str) -> String {
    format!("folder:{id}")
}

fn folder_of_key(key: &str) -> Option<&str> {
    key.strip_prefix("folder:")
}

fn seed_state(old: &FrameSnapshot, old_folder: Option<&str>) -> MotionState {
    let alpha = if old_folder.is_some() { 1.0 - OTHER_TILES_DIM } else { 1.0 };
    let mut tiles = HashMap::new();
    let mut meta = HashMap::new();
    for t in &old.top {
        if t.key.is_empty() || !t.shown {
            continue;
        }
        tiles.insert(t.key.clone(), TileAnim { x: Animated::new(t.rect.x), y: Animated::new(t.rect.y), opacity: Animated::new(alpha) });
        meta.insert(t.key.clone(), t.clone());
    }
    let card = old.panel.as_ref().map(|p| CardAnim {
        x: Animated::new(p.rect.x),
        y: Animated::new(p.rect.y),
        w: Animated::new(p.rect.w),
        h: Animated::new(p.rect.h),
        bg: Animated::new(1.0),
    });
    let content = old.panel.as_ref().map(|p| ContentAnim { folder: p.folder.clone(), panel: p.clone(), opacity: Animated::new(1.0) });
    let blur = Animated::new(if old_folder.is_some() { OTHER_TILES_BLUR } else { 0.0 });
    let tail_opacity = Animated::new(if old_folder.is_some() { 1.0 - OTHER_TILES_DIM } else { 1.0 });
    MotionState { target_folder: old_folder.map(str::to_string), tiles, meta, card, content, fading: vec![], tail_y: Animated::new(old.pins_height), tail_opacity, blur }
}

impl MotionState {
    pub(crate) fn target_folder(&self) -> Option<String> {
        self.target_folder.clone()
    }
}

impl FolderMotion {
    pub(crate) fn finish_at(&self) -> Instant {
        self.finish_at
    }

    /// Hand the animated values over to a new transition and return the visual root
    /// that must be detached from the page.
    pub(crate) fn into_parts(self) -> (ContainerVisual, MotionState) {
        (self.root, self.state)
    }

    /// Build (or rebuild, when a gesture interrupts one) the whole local transition.
    ///
    /// `old` describes the pinned grid of the state that was on screen; it is only
    /// read when `prev` is absent (the transition starts from rest).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build(
        cx: &Cx,
        graph: &ContainerVisual,
        glass: &Glass,
        page_px: (f32, f32),
        old: &FrameSnapshot,
        new: &FrameSnapshot,
        old_folder: Option<&str>,
        new_folder: Option<&str>,
        scroll: f32,
        view_h: f32,
        prev: Option<MotionState>,
        spring: Spring,
        now: Instant,
    ) -> Result<FolderMotion> {
        let k = cx.scale;
        let gfx = cx.gfx;
        let c = &gfx.compositor;
        let body_w = start::BODY_WIDTH;
        let tile_w = body_w / start::COLS as f32;
        // Content outside the viewport (with a margin for blur and spring overshoot) never
        // shows during this local motion. Keeping those layers out makes a long Recent /
        // All apps tail cost no more than the visible rows.
        const MOTION_MARGIN: f32 = 64.0;
        let visible_top = scroll - MOTION_MARGIN;
        let visible_bottom = scroll + view_h + MOTION_MARGIN;
        let mut state = prev.unwrap_or_else(|| seed_state(old, old_folder));
        let carried_folder = state.target_folder.clone();
        let target_alpha = if new_folder.is_some() { 1.0 - OTHER_TILES_DIM } else { 1.0 };
        let new_keys: Vec<&str> = new.top.iter().filter(|t| t.shown && !t.key.is_empty()).map(|t| t.key.as_str()).collect();

        // Tiles that disappear (the clicked folder tile, or an interrupted returning
        // tile) fade out where they are while continuing their last glide.
        let ghost_keys: Vec<String> = state.tiles.keys().filter(|key| !new_keys.contains(&key.as_str())).cloned().collect();

        // Targets for every tile that stays or appears.
        let mut tile_targets: HashMap<String, (f32, f32, f32)> = HashMap::new();
        for key in &ghost_keys {
            if let Some(ta) = state.tiles.get(key) {
                tile_targets.insert(key.clone(), (ta.x.target(), ta.y.target(), 0.0));
            }
        }
        for t in &new.top {
            if !t.shown || t.key.is_empty() {
                continue;
            }
            let key = t.key.clone();
            if state.tiles.contains_key(&key) {
                tile_targets.insert(key.clone(), (t.rect.x, t.rect.y, target_alpha));
            } else {
                // A tile that appears: the folder tile coming back from the card, or
                // a tile restored by an interrupted transition. It starts at the
                // card's current corner, invisible, and glides to its cell.
                let appearance_id = folder_of_key(&key);
                let (ix, iy) = match &state.card {
                    Some(card) if appearance_id.is_some_and(|id| carried_folder.as_deref() == Some(id) || old_folder == Some(id)) => (card.x.value(now), card.y.value(now)),
                    _ => (t.rect.x, t.rect.y),
                };
                state.tiles.insert(key.clone(), TileAnim { x: Animated::new(ix), y: Animated::new(iy), opacity: Animated::new(0.0) });
                tile_targets.insert(key.clone(), (t.rect.x, t.rect.y, target_alpha));
            }
            state.meta.insert(key, t.clone());
        }

        // Card target: the open panel, or the grid cell of the folder being folded away.
        let mut card_target: Option<(Rect, f32)> = None;
        if let Some(panel) = &new.panel {
            if state.card.is_none() {
                let (r, bg) = match &old.panel {
                    Some(p) => (p.rect, 1.0),
                    None => {
                        let tile = old.top.iter().find(|t| matches!(&t.kind, TileKind::Folder(f) if f.id == panel.folder.id)).map(|t| t.rect).unwrap_or(panel.rect);
                        (tile, 0.0)
                    }
                };
                state.card = Some(CardAnim { x: Animated::new(r.x), y: Animated::new(r.y), w: Animated::new(r.w), h: Animated::new(r.h), bg: Animated::new(bg) });
            }
            card_target = Some((panel.rect, 1.0));
        } else if state.card.is_some() {
            let closing = carried_folder.clone().or_else(|| old_folder.map(str::to_string));
            let target = closing.as_deref().and_then(|id| {
                let key = folder_tile_key(id);
                new.top.iter().find(|t| t.key == key).map(|t| t.rect)
            });
            let card = state.card.as_ref().unwrap();
            let r = target.unwrap_or_else(|| rect(card.x.value(now), card.y.value(now), card.w.value(now), card.h.value(now)));
            card_target = Some((r, 0.0));
        }

        // Folder contents: the new folder's grid fades in, the old one's fades out.
        let mut old_content = state.content.take();
        let mut fading = std::mem::take(&mut state.fading);
        if let Some(panel) = &new.panel {
            let id = panel.folder.id.clone();
            let same = |c: &ContentAnim| c.folder.id == id && c.panel.rect.x == panel.rect.x && c.panel.rect.y == panel.rect.y && c.panel.rect.w == panel.rect.w && c.panel.rect.h == panel.rect.h;
            let reused = match old_content.take() {
                Some(c) if same(&c) => Some(c),
                Some(c) => {
                    fading.push(c);
                    None
                }
                None => None,
            };
            let reused = reused.or_else(|| {
                let pos = fading.iter().position(same)?;
                Some(fading.remove(pos))
            });
            let content = reused.unwrap_or_else(|| ContentAnim { folder: panel.folder.clone(), panel: panel.clone(), opacity: Animated::new(0.0) });
            state.content = Some(content);
        }
        fading.retain(|c| c.opacity.value(now) > 0.002);
        state.fading = fading;

        // Prepare every scalar: one spring, one start time, each from its own current state.
        let tile_d: HashMap<String, (Driven, Driven, Driven)> = state
            .tiles
            .iter_mut()
            .map(|(key, ta)| {
                let (tx, ty, top) = tile_targets.get(key).copied().unwrap_or((ta.x.target(), ta.y.target(), 0.0));
                (key.clone(), (prep(&mut ta.x, tx, Some(spring), now), prep(&mut ta.y, ty, Some(spring), now), prep(&mut ta.opacity, top, Some(spring), now)))
            })
            .collect();
        let card_d = match (&mut state.card, card_target) {
            (Some(card), Some((r, bg))) => Some((prep(&mut card.x, r.x, Some(spring), now), prep(&mut card.y, r.y, Some(spring), now), prep(&mut card.w, r.w, Some(spring), now), prep(&mut card.h, r.h, Some(spring), now), prep(&mut card.bg, bg, Some(spring), now))),
            _ => None,
        };
        let content_d = state.content.as_mut().map(|c| prep(&mut c.opacity, 1.0, Some(spring), now));
        let fading_d: Vec<Driven> = state.fading.iter_mut().map(|c| prep(&mut c.opacity, 0.0, Some(spring), now)).collect();
        let tail_d = prep(&mut state.tail_y, new.pins_height, Some(spring), now);
        let tail_opacity_d = prep(&mut state.tail_opacity, if new_folder.is_some() { 1.0 - OTHER_TILES_DIM } else { 1.0 }, Some(spring), now);
        let blur_target = if new_folder.is_some() { OTHER_TILES_BLUR } else { 0.0 };
        let blur_d = prep(&mut state.blur, blur_target, Some(spring), now);
        // The folder being opened (or folded away) stays sharp; every other pinned tile blurs.
        let active_folder = new_folder.map(str::to_string).or_else(|| carried_folder.clone()).or_else(|| old_folder.map(str::to_string));
        let blur_factory = smooth_compose::effect::blur_factory(c, OTHER_TILES_BLUR * k)?;
        let blur_prop = HSTRING::from(smooth_compose::effect::BLUR_PROPERTY);

        // ---- visuals -------------------------------------------------------------
        let page_w_dip = page_px.0 / k;
        let ay = glass.anchor().1;
        let h1 = page_px.1;
        let shape_now = glass.shape(now);
        let h_now = shape_now.rect.h;
        let motion_root = c.CreateContainerVisual()?;
        motion_root.SetSize(Vector2 { X: page_px.0, Y: page_px.1 })?;

        // Search row and footer are tied to the glass shape: they never scale or fade,
        // they only follow its edge when the outer menu has to grow or shrink.
        let search = gfx.layer()?;
        start::paint_search_layer(&search, cx, page_w_dip);
        search.visual.SetOffset(Vector3 { X: 0.0, Y: ay * (h1 - h_now), Z: 0.0 })?;
        glass.bind(&search.visual, h!("Offset"), &format!("Vector3(0, {ay:.4} * ({h1:.3} - g.h), 0)"))?;
        motion_root.Children()?.InsertAtTop(&search.visual)?;

        // Body viewport: its top rides the same edge, its height follows the glass.
        let body = c.CreateContainerVisual()?;
        body.SetClip(&c.CreateInsetClip()?)?;
        let body_x = start::PAD * k;
        let chrome_px = (start::BODY_TOP + start::BODY_BOTTOM) * k;
        let body_w_px = body_w * k;
        body.SetOffset(Vector3 { X: body_x, Y: ay * (h1 - h_now) + start::BODY_TOP * k, Z: 0.0 })?;
        body.SetSize(Vector2 { X: body_w_px, Y: h_now - chrome_px })?;
        glass.bind(&body, h!("Offset"), &format!("Vector3({body_x:.3}, {ay:.4} * ({h1:.3} - g.h) + {:.3}, 0)", start::BODY_TOP * k))?;
        glass.bind(&body, h!("Size"), &format!("Vector2({body_w_px:.3}, g.h - {chrome_px:.3})"))?;
        motion_root.Children()?.InsertAtTop(&body)?;
        // Same scroll position as the steady body has while hiding under this motion.
        let scroller = c.CreateContainerVisual()?;
        scroller.SetOffset(Vector3 { X: 0.0, Y: -(scroll * k).round(), Z: 0.0 })?;
        body.Children()?.InsertAtTop(&scroller)?;

        let footer = gfx.layer()?;
        start::paint_footer_layer(&footer, cx, page_w_dip);
        let foot_h_px = start::FOOT_H * k;
        footer.visual.SetOffset(Vector3 { X: 0.0, Y: h_now * (1.0 - ay) + h1 * ay - foot_h_px, Z: 0.0 })?;
        glass.bind(&footer.visual, h!("Offset"), &format!("Vector3(0, g.h * {:.4} + {h1:.3} * {ay:.4} - {foot_h_px:.3}, 0)", 1.0 - ay))?;
        motion_root.Children()?.InsertAtTop(&footer.visual)?;

        // Pinned heading (static in the body, moves with the viewport).
        let heading = gfx.layer()?;
        start::paint_heading_layer(&heading, cx, body_w, new.empty);
        scroller.Children()?.InsertAtTop(&heading.visual)?;

        // Tail below the grid: slides with the grid's bottom edge and recedes with the
        // other inactive content while a folder is open. Only the part that can pass
        // through the viewport is painted.
        let tail_min = tail_d.from.min(tail_d.to);
        let tail_max = tail_d.from.max(tail_d.to);
        let tail_top = (scroll - tail_max - MOTION_MARGIN).max(0.0);
        let tail_end = (scroll + view_h - tail_min + MOTION_MARGIN).min(new.tail_h);
        if new.tail_h > 0.01 && tail_end - tail_top > 0.01 {
            let tail_h = (tail_end - tail_top).max(1.0);
            let tail = gfx.layer()?;
            start::paint_tail_region_layer(&tail, cx, body_w, new.tail_h, tail_top, tail_h);
            tail.visual.SetOffset(Vector3 { X: 0.0, Y: (tail_d.from + tail_top) * k, Z: 0.0 })?;
            apply(&tail_d, &tail.visual, h!("Offset.Y"), k, tail_top, 1.0)?;
            let brush = blur_factory.CreateBrush()?;
            brush.SetSourceParameter(h!("source"), tail.brush())?;
            tail.visual.SetBrush(&brush)?;
            apply(&blur_d, &brush, &blur_prop, k, 0.0, 1.0)?;
            tail.visual.SetOpacity(tail_opacity_d.from.clamp(0.0, 1.0))?;
            apply(&tail_opacity_d, &tail.visual, h!("Opacity"), 1.0, 0.0, 1.0)?;
            scroller.Children()?.InsertAtTop(&tail.visual)?;
        }

        // Card shapes and content, painted once and driven by the card's spring.
        let bounds_dip = old.pins_height.max(new.pins_height).max(old.panel.as_ref().map_or(0.0, |p| p.rect.bottom())).max(new.panel.as_ref().map_or(0.0, |p| p.rect.bottom())) + 80.0;
        let bounds = Vector2 { X: body_w_px, Y: bounds_dip * k };
        let mut card_visuals: Vec<Visual> = vec![];
        if let (Some(_), Some((x, y, w, h, bg))) = (&state.card, &card_d) {
            let make_shape = |stroke: bool, color: smooth_core::color::Color, radius: f32| -> Result<(ShapeVisual, CompositionRoundedRectangleGeometry)> {
                let visual = c.CreateShapeVisual()?;
                visual.SetSize(bounds)?;
                let geo = c.CreateRoundedRectangleGeometry()?;
                geo.SetCornerRadius(Vector2 { X: radius, Y: radius })?;
                let shape = c.CreateSpriteShapeWithGeometry(&geo)?;
                let brush = c.CreateColorBrushWithColor(ui_color(color))?;
                if stroke {
                    shape.SetStrokeThickness(k.max(1.0))?;
                    shape.SetStrokeBrush(&brush)?;
                } else {
                    shape.SetFillBrush(&brush)?;
                }
                visual.Shapes()?.Append(&shape)?;
                visual.SetOpacity(bg.from.clamp(0.0, 1.0))?;
                Ok((visual, geo))
            };
            let pal = &cx.st.pal;
            let (fill, fill_geo) = make_shape(false, pal.card, CARD_RADIUS * k)?;
            apply(x, &fill_geo, h!("Offset.X"), k, 0.0, 1.0)?;
            apply(y, &fill_geo, h!("Offset.Y"), k, 0.0, 1.0)?;
            apply(w, &fill_geo, h!("Size.X"), k, 0.0, 1.0)?;
            apply(h, &fill_geo, h!("Size.Y"), k, 0.0, 1.0)?;
            apply(bg, &fill, h!("Opacity"), 1.0, 0.0, 1.0)?;
            let (line, line_geo) = make_shape(true, pal.line, (CARD_RADIUS - 0.5).max(0.0) * k)?;
            apply(x, &line_geo, h!("Offset.X"), k, 0.5, 1.0)?;
            apply(y, &line_geo, h!("Offset.Y"), k, 0.5, 1.0)?;
            apply(w, &line_geo, h!("Size.X"), k, -1.0, 1.0)?;
            apply(h, &line_geo, h!("Size.Y"), k, -1.0, 1.0)?;
            apply(bg, &line, h!("Opacity"), 1.0, 0.0, 1.0)?;
            card_visuals.push(fill.cast()?);
            card_visuals.push(line.cast()?);
        }

        let add_content = |holder: &ContainerVisual, content: &ContentAnim, opacity: &Driven, driven: Option<&(Driven, Driven, Driven, Driven, Driven)>| -> Result<()> {
            let Some((x, y, w, h, _)) = driven else { return Ok(()) };
            let layer: Layer = gfx.layer()?;
            start::paint_panel_content_layer(&layer, cx, &content.folder, &content.panel);
            let k_local = k;
            let panel = &content.panel.rect;
            layer.visual.SetOffset(Vector3 { X: panel.x * k_local, Y: panel.y * k_local, Z: 0.0 })?;
            let geo = c.CreateRoundedRectangleGeometry()?;
            geo.SetCornerRadius(Vector2 { X: (CARD_RADIUS - 1.0).max(0.0) * k_local, Y: (CARD_RADIUS - 1.0).max(0.0) * k_local })?;
            let clip = c.CreateGeometricClipWithGeometry(&geo)?;
            layer.visual.SetClip(&clip)?;
            apply(x, &geo, h!("Offset.X"), k_local, 1.0 - panel.x, 1.0)?;
            apply(y, &geo, h!("Offset.Y"), k_local, 1.0 - panel.y, 1.0)?;
            apply(w, &geo, h!("Size.X"), k_local, -2.0, 1.0)?;
            apply(h, &geo, h!("Size.Y"), k_local, -2.0, 1.0)?;
            layer.visual.SetOpacity(opacity.from.clamp(0.0, 1.0))?;
            apply(opacity, &layer.visual, h!("Opacity"), 1.0, 0.0, 1.0)?;
            holder.Children()?.InsertAtTop(&layer.visual)?;
            Ok(())
        };

        let closing = new.panel.is_none();
        let insert_tiles = |holder: &ContainerVisual| -> Result<()> {
            for key in state.tiles.keys() {
                let Some((dx, dy, dop)) = tile_d.get(key) else { continue };
                let Some(tile) = state.meta.get(key) else { continue };
                let top = dy.from.min(dy.to);
                let bottom = dy.from.max(dy.to) + tile.rect.h.max(1.0);
                if bottom < visible_top || top > visible_bottom {
                    continue;
                }
                let layer = gfx.layer()?;
                start::paint_tile_layer(&layer, cx, tile, tile_w);
                layer.visual.SetOffset(Vector3 { X: dx.from * k, Y: dy.from * k, Z: 0.0 })?;
                layer.visual.SetOpacity(dop.from.clamp(0.0, 1.0))?;
                apply(dx, &layer.visual, h!("Offset.X"), k, 0.0, 1.0)?;
                apply(dy, &layer.visual, h!("Offset.Y"), k, 0.0, 1.0)?;
                apply(dop, &layer.visual, h!("Opacity"), 1.0, 0.0, 1.0)?;
                let sharp = folder_of_key(key).is_some_and(|id| active_folder.as_deref() == Some(id));
                if !sharp {
                    let brush = blur_factory.CreateBrush()?;
                    brush.SetSourceParameter(h!("source"), layer.brush())?;
                    layer.visual.SetBrush(&brush)?;
                    apply(&blur_d, &brush, &blur_prop, k, 0.0, 1.0)?;
                }
                holder.Children()?.InsertAtTop(&layer.visual)?;
            }
            Ok(())
        };
        let add_contents = |holder: &ContainerVisual| -> Result<()> {
            for (content, op) in state.fading.iter().zip(fading_d.iter()) {
                add_content(holder, content, op, card_d.as_ref())?;
            }
            if let (Some(content), Some(op)) = (&state.content, &content_d) {
                add_content(holder, content, op, card_d.as_ref())?;
            }
            Ok(())
        };

        if closing {
            // While the folder folds away, the returning tiles sit above its card and
            // frame so the frame never covers the icons coming back to their places.
            for v in &card_visuals {
                scroller.Children()?.InsertAtTop(v)?;
            }
            add_contents(&scroller)?;
            insert_tiles(&scroller)?;
        } else {
            // While it opens, the card and its contents sit above the grid; the tiles
            // it covers slide out from behind its edges.
            insert_tiles(&scroller)?;
            for v in &card_visuals {
                scroller.Children()?.InsertAtTop(v)?;
            }
            add_contents(&scroller)?;
        }

        graph.Children()?.InsertAtTop(&motion_root)?;
        state.target_folder = new_folder.map(str::to_string);
        let settle = spring.settle(0.0005);
        let finish_at = now + Duration::from_secs_f32(settle + 0.04);
        Ok(FolderMotion { root: motion_root, state, finish_at })
    }
}
