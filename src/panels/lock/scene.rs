use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::wallpaper::{LockWallpaper, compute_cover_bounds};
use crate::core::config;
use crate::core::listeners::Subscription;
use crate::panels::background::{self, Backdrop, clock::Clock};
use crate::ui::anim::{self, Motion};
use crate::ui::theme::SharedTheme;
use crate::ui::widgets::display::paint::Paint;

const ZOOM: f64 = 1.1;
const ZOOM_MILLIS: f64 = 400.0;
const WASH: f32 = 0.3;
const UNLOCK_MILLIS: f64 = 400.0;

enum DesktopLayer {
    Veil,
    Wallpaper(gdk::Texture, graphene::Rect),
}

struct Layer {
    sharp_texture: Option<gdk::Texture>,
    blur_texture: Option<gdk::Texture>,
    bounds: graphene::Rect,
}

pub(super) struct Scene {
    pub(super) root: gtk4::Overlay,
    paint: Paint,
    clock: Rc<Clock>,
    clock_holder: gtk4::Box,
    zoom: Rc<Motion>,
    unlock_progress: Rc<Motion>,
    is_leaving: Cell<bool>,
    is_blur_enabled: Cell<bool>,
    connector: String,
    monitor: gdk::Monitor,
    wallpaper: Rc<LockWallpaper>,
    theme: SharedTheme,
    subscriptions: RefCell<Vec<Subscription>>,
}

impl Scene {
    pub(super) fn new(
        theme: &SharedTheme,
        monitor: &gdk::Monitor,
        wallpaper: &Rc<LockWallpaper>,
        should_animate: bool,
    ) -> Rc<Self> {
        let area = monitor.geometry();
        let screen = (area.width() as f64, area.height() as f64);
        let clock = Clock::new(theme, screen);
        clock.set_locked(true);
        clock.root.set_can_target(false);
        let paint = Paint::new(|_, _, _| {});
        let clock_holder = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        clock_holder.set_can_target(false);
        clock_holder.append(&clock.root);
        let root = gtk4::Overlay::new();
        root.set_child(Some(&paint));
        root.add_overlay(&clock_holder);
        let scene = Rc::new(Scene {
            root: root.clone(),
            zoom: Motion::new(&paint, 1.0, ZOOM_MILLIS, anim::EXPRESSIVE_DEFAULT),
            unlock_progress: Motion::new(&paint, 0.0, UNLOCK_MILLIS, anim::EXPRESSIVE_DEFAULT),
            is_leaving: Cell::new(false),
            paint: paint.clone(),
            clock: clock.clone(),
            clock_holder: clock_holder.clone(),
            is_blur_enabled: Cell::new(true),
            connector: crate::connector(monitor),
            monitor: monitor.clone(),
            wallpaper: wallpaper.clone(),
            theme: theme.clone(),
            subscriptions: RefCell::new(Vec::new()),
        });

        root.connect_get_child_position({
            let clock = Rc::downgrade(&clock);
            let clock_holder = clock_holder.downgrade();
            let connector = scene.connector.clone();
            move |_, child| {
                let clock_holder = clock_holder.upgrade().filter(|holder| child == holder)?;
                let clock = clock.upgrade()?;
                if let Some(position) = background::backdrop(&connector)
                    .and_then(|backdrop| backdrop.clock_random_position)
                {
                    clock.set_random_position(position);
                }
                let width = clock_holder.measure(gtk4::Orientation::Horizontal, -1).1;
                let height = clock_holder.measure(gtk4::Orientation::Vertical, -1).1;
                let (x, y) = clock.position(width as f64, height as f64);
                Some(gdk::Rectangle::new(
                    x.round() as i32,
                    y.round() as i32,
                    width,
                    height,
                ))
            }
        });
        clock.connect_moved({
            let root = root.downgrade();
            move || {
                if let Some(root) = root.upgrade() {
                    root.queue_allocate();
                }
            }
        });
        paint.set_draw({
            let scene = Rc::downgrade(&scene);
            move |snapshot, width, height| {
                if let Some(scene) = scene.upgrade() {
                    scene.draw(snapshot, width, height);
                }
            }
        });
        let backdrop_subscription = background::subscribe_backdrops({
            let scene = Rc::downgrade(&scene);
            move |connector| {
                if let Some(scene) = scene.upgrade().filter(|scene| scene.connector == connector) {
                    scene.follow_backdrop();
                }
            }
        });
        let wallpaper_subscription = wallpaper.subscribe({
            let scene = Rc::downgrade(&scene);
            move || {
                if let Some(scene) = scene.upgrade() {
                    scene.follow_backdrop();
                }
            }
        });
        scene
            .subscriptions
            .replace(vec![backdrop_subscription, wallpaper_subscription]);
        if !should_animate {
            scene.zoom.jump(read_blur().1);
        }
        scene.follow_backdrop();
        scene
    }

    pub(super) fn follow_palette(&self) {
        self.clock.refresh();
        self.paint.queue_draw();
    }

    pub(super) fn is_animating(&self) -> bool {
        self.zoom.is_running() || self.unlock_progress.is_running()
    }

    fn follow_backdrop(&self) {
        let backdrop = background::backdrop(&self.connector);
        self.clock.root.set_visible(backdrop.is_some());
        let is_safety_enforced =
            if self.wallpaper.picture().is_some() || self.wallpaper.is_pending() {
                self.wallpaper.is_safety_enforced()
            } else {
                backdrop
                    .as_ref()
                    .is_some_and(|backdrop| backdrop.is_safety_enforced)
            };
        self.clock.set_safety_enforced(is_safety_enforced);
        self.root.queue_allocate();
        let (is_blur_enabled, zoom) = read_blur();
        self.is_blur_enabled.set(is_blur_enabled);
        if !self.is_leaving.get() {
            self.zoom.to(zoom);
        }
        self.paint.queue_draw();
    }

    fn read_layer(&self) -> Option<Layer> {
        if let Some(picture) = self.wallpaper.picture() {
            if self.wallpaper.is_safety_enforced()
                || picture.is_blurred && !self.is_blur_enabled.get()
            {
                return None;
            }
            let area = self.monitor.geometry();
            let screen = (area.width() as f64, area.height() as f64);
            let (x, y, width, height) = compute_cover_bounds(picture.size, screen);
            let texture = Some(picture.texture);
            let (sharp_texture, blur_texture) = if picture.is_blurred {
                (None, texture)
            } else {
                (texture, None)
            };
            return Some(Layer {
                sharp_texture,
                blur_texture,
                bounds: graphene::Rect::new(x as f32, y as f32, width as f32, height as f32),
            });
        }
        if self.wallpaper.is_pending() {
            return None;
        }
        let backdrop = background::backdrop(&self.connector)?;
        let has_texture = backdrop.texture.is_some() || backdrop.blur_texture.is_some();
        if backdrop.is_safety_enforced || !has_texture {
            return None;
        }
        let bounds = compute_backdrop_bounds(&backdrop);
        Some(Layer {
            sharp_texture: backdrop.texture,
            blur_texture: backdrop.blur_texture,
            bounds,
        })
    }

    fn read_desktop_layer(&self) -> Option<DesktopLayer> {
        let backdrop = background::backdrop(&self.connector)?;
        if backdrop.is_safety_enforced {
            return Some(DesktopLayer::Veil);
        }
        let bounds = compute_backdrop_bounds(&backdrop);
        let texture = backdrop.texture?;
        Some(DesktopLayer::Wallpaper(texture, bounds))
    }

    fn draw(&self, snapshot: &gtk4::Snapshot, width: f32, height: f32) {
        let progress = self.unlock_progress.get() as f32;
        if progress > 0.0 {
            match self.read_desktop_layer() {
                Some(DesktopLayer::Veil) => {
                    let veil = background::mix_veil_color(&self.theme.borrow());
                    snapshot.append_color(&veil, &graphene::Rect::new(0.0, 0.0, width, height));
                }
                Some(DesktopLayer::Wallpaper(texture, bounds)) => {
                    self.append_zoomed(snapshot, &bounds, |snapshot| {
                        snapshot.append_scaled_texture(
                            &texture,
                            choose_filter(&texture, &bounds),
                            &bounds,
                        );
                    });
                }
                None => {}
            }
            snapshot.push_opacity((1.0 - progress) as f64);
            let base = self.theme.borrow().colors.col_layer0_base;
            snapshot.append_color(&base, &graphene::Rect::new(0.0, 0.0, width, height));
        }
        self.draw_lock_layer(snapshot);
        if progress > 0.0 {
            snapshot.pop();
        }
    }

    fn draw_lock_layer(&self, snapshot: &gtk4::Snapshot) {
        let Some(layer) = self.read_layer() else {
            return;
        };
        let bounds = layer.bounds;
        if !self.is_blur_enabled.get() {
            if let Some(texture) = layer.sharp_texture {
                snapshot.append_scaled_texture(&texture, choose_filter(&texture, &bounds), &bounds);
            }
            return;
        }
        let Some(texture) = layer.blur_texture.or(layer.sharp_texture) else {
            return;
        };
        self.append_zoomed(snapshot, &bounds, |snapshot| {
            snapshot.append_scaled_texture(&texture, gsk::ScalingFilter::Linear, &bounds);
            let mut wash = self.theme.borrow().colors.col_layer0;
            wash.set_alpha(wash.alpha() * WASH);
            snapshot.append_color(&wash, &bounds);
        });
    }

    fn append_zoomed(
        &self,
        snapshot: &gtk4::Snapshot,
        bounds: &graphene::Rect,
        append: impl FnOnce(&gtk4::Snapshot),
    ) {
        let center = graphene::Point::new(
            bounds.x() + bounds.width() / 2.0,
            bounds.y() + bounds.height() / 2.0,
        );
        let scale = self.zoom.get() as f32;
        snapshot.save();
        snapshot.translate(&center);
        snapshot.scale(scale, scale);
        snapshot.translate(&graphene::Point::new(-center.x(), -center.y()));
        append(snapshot);
        snapshot.restore();
    }

    pub(super) fn leave(self: &Rc<Self>, is_immediate: bool, on_left: impl FnOnce() + 'static) {
        if self.is_leaving.replace(true) {
            return;
        }
        if is_immediate {
            self.zoom.jump(1.0);
            self.unlock_progress.jump(1.0);
            self.clock_holder.set_opacity(0.0);
            self.paint.queue_draw();
        } else {
            self.zoom.to_over(1.0, UNLOCK_MILLIS);
            self.unlock_progress.to_over(1.0, UNLOCK_MILLIS);
        }
        let scene = Rc::downgrade(self);
        let is_final_draw_queued = Cell::new(false);
        let on_left = RefCell::new(Some(on_left));
        self.paint.add_tick_callback(move |paint, _| {
            let Some(scene) = scene.upgrade() else {
                return glib::ControlFlow::Break;
            };
            scene
                .clock_holder
                .set_opacity(1.0 - scene.unlock_progress.get());
            if scene.unlock_progress.is_running() || scene.zoom.is_running() {
                return glib::ControlFlow::Continue;
            }
            if !is_final_draw_queued.replace(true) {
                paint.queue_draw();
                return glib::ControlFlow::Continue;
            }
            if let Some(on_left) = on_left.take() {
                on_left();
            }
            glib::ControlFlow::Break
        });
    }
}

fn compute_backdrop_bounds(backdrop: &Backdrop) -> graphene::Rect {
    let (x, y) = backdrop.origin;
    let (width, height) = backdrop.size;
    graphene::Rect::new(x as f32, y as f32, width as f32, height as f32)
}

fn choose_filter(texture: &gdk::Texture, bounds: &graphene::Rect) -> gsk::ScalingFilter {
    let is_unscaled =
        texture.width() as f32 == bounds.width() && texture.height() as f32 == bounds.height();
    if is_unscaled {
        gsk::ScalingFilter::Nearest
    } else {
        gsk::ScalingFilter::Linear
    }
}

fn read_blur() -> (bool, f64) {
    if !config::value_bool("/lock/blur/enable", true) {
        return (false, 1.0);
    }
    (true, config::value_f64("/lock/blur/extraZoom", ZOOM))
}
