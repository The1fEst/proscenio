use gtk4::gdk;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::core::config;
use crate::core::listeners::Subscription;
use crate::panels::background::{self, clock::Clock};
use crate::ui::anim::{self, Motion};
use crate::ui::theme::SharedTheme;
use crate::ui::widgets::display::paint::Paint;

const ZOOM: f64 = 1.1;
const ZOOM_MILLIS: f64 = 400.0;
const WASH: f32 = 0.3;

pub(super) struct Scene {
    pub(super) root: gtk4::Overlay,
    paint: Paint,
    clock: Rc<Clock>,
    zoom: Rc<Motion>,
    is_blur_enabled: Cell<bool>,
    connector: String,
    theme: SharedTheme,
    subscription: RefCell<Option<Subscription>>,
}

impl Scene {
    pub(super) fn new(
        theme: &SharedTheme,
        monitor: &gdk::Monitor,
        should_animate: bool,
    ) -> Rc<Self> {
        let area = monitor.geometry();
        let clock = Clock::new(theme, (area.width() as f64, area.height() as f64));
        clock.set_locked(true);
        clock.root.set_can_target(false);
        let paint = Paint::new(|_, _, _| {});
        let root = gtk4::Overlay::new();
        root.set_child(Some(&paint));
        root.add_overlay(&clock.root);
        let scene = Rc::new(Scene {
            root: root.clone(),
            zoom: Motion::new(&paint, 1.0, ZOOM_MILLIS, anim::EXPRESSIVE_DEFAULT),
            paint: paint.clone(),
            clock: clock.clone(),
            is_blur_enabled: Cell::new(true),
            connector: crate::connector(monitor),
            theme: theme.clone(),
            subscription: RefCell::new(None),
        });

        root.connect_get_child_position({
            let clock = Rc::downgrade(&clock);
            let connector = scene.connector.clone();
            move |_, child| {
                let clock = clock.upgrade().filter(|clock| *child == clock.root)?;
                if let Some(position) = background::backdrop(&connector)
                    .and_then(|backdrop| backdrop.clock_random_position)
                {
                    clock.set_random_position(position);
                }
                let width = child.measure(gtk4::Orientation::Horizontal, -1).1;
                let height = child.measure(gtk4::Orientation::Vertical, -1).1;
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
            move |snapshot, _, _| {
                if let Some(scene) = scene.upgrade() {
                    scene.draw(snapshot);
                }
            }
        });
        let subscription = background::subscribe_backdrops({
            let scene = Rc::downgrade(&scene);
            move |connector| {
                if let Some(scene) = scene.upgrade().filter(|scene| scene.connector == connector) {
                    scene.follow_backdrop();
                }
            }
        });
        scene.subscription.replace(Some(subscription));
        if !should_animate {
            scene.zoom.jump(read_blur().1);
        }
        scene.follow_backdrop();
        scene
    }

    pub(super) fn is_animating(&self) -> bool {
        self.zoom.is_running()
    }

    fn follow_backdrop(&self) {
        let backdrop = background::backdrop(&self.connector);
        self.clock.root.set_visible(backdrop.is_some());
        let is_safety_enforced = backdrop
            .as_ref()
            .is_some_and(|backdrop| backdrop.is_safety_enforced);
        self.clock.set_safety_enforced(is_safety_enforced);
        self.root.queue_allocate();
        let (is_blur_enabled, zoom) = read_blur();
        self.is_blur_enabled.set(is_blur_enabled);
        self.zoom.to(zoom);
        self.paint.queue_draw();
    }

    fn draw(&self, snapshot: &gtk4::Snapshot) {
        let Some(backdrop) = background::backdrop(&self.connector) else {
            return;
        };
        let Some(texture) = backdrop.texture.filter(|_| !backdrop.is_safety_enforced) else {
            return;
        };
        let (x, y) = backdrop.origin;
        let bounds = graphene::Rect::new(
            x as f32,
            y as f32,
            texture.width() as f32,
            texture.height() as f32,
        );
        if !self.is_blur_enabled.get() {
            snapshot.append_scaled_texture(&texture, gsk::ScalingFilter::Nearest, &bounds);
            return;
        }
        let center = graphene::Point::new(
            bounds.x() + bounds.width() / 2.0,
            bounds.y() + bounds.height() / 2.0,
        );
        let scale = self.zoom.get() as f32;
        snapshot.save();
        snapshot.translate(&center);
        snapshot.scale(scale, scale);
        snapshot.translate(&graphene::Point::new(-center.x(), -center.y()));
        let texture = backdrop.blur_texture.unwrap_or(texture);
        snapshot.append_scaled_texture(&texture, gsk::ScalingFilter::Linear, &bounds);
        let mut wash = self.theme.borrow().colors.col_layer0;
        wash.set_alpha(wash.alpha() * WASH);
        snapshot.append_color(&wash, &bounds);
        snapshot.restore();
    }
}

fn read_blur() -> (bool, f64) {
    if !config::value_bool("/lock/blur/enable", true) {
        return (false, 1.0);
    }
    (true, config::value_f64("/lock/blur/extraZoom", ZOOM))
}
