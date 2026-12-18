use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{graphene, gsk};
use std::cell::{Cell, RefCell};

const STICKY_CLASS: &str = "settings-sticky-header";

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct StickySection {
        pub spacing: Cell<i32>,
        pub content: RefCell<Option<gtk4::Widget>>,
        pub header: RefCell<Option<gtk4::Widget>>,
        pub is_header_sticky: Cell<bool>,
        pub scroll_watch: RefCell<Option<(glib::WeakRef<gtk4::Adjustment>, glib::SignalHandlerId)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StickySection {
        const NAME: &'static str = "ProscenioStickySection";
        type Type = super::StickySection;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for StickySection {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
            self.content.take();
            self.header.take();
        }
    }

    impl WidgetImpl for StickySection {
        fn realize(&self) {
            self.parent_realize();
            let Some(adjustment) = self.viewport().and_then(|viewport| viewport.vadjustment())
            else {
                return;
            };
            let section = self.obj().downgrade();
            let handler = adjustment.connect_value_changed(move |_| {
                if let Some(section) = section.upgrade() {
                    section.imp().follow_scroll();
                }
            });
            self.scroll_watch
                .replace(Some((adjustment.downgrade(), handler)));
            self.follow_scroll();
        }

        fn unrealize(&self) {
            if let Some((adjustment, handler)) = self.scroll_watch.take()
                && let Some(adjustment) = adjustment.upgrade()
            {
                adjustment.disconnect(handler);
            }
            self.parent_unrealize();
        }

        fn request_mode(&self) -> gtk4::SizeRequestMode {
            gtk4::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk4::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let header = self.visible_header();
            let content = self.content.borrow().clone();
            let children = header.iter().chain(content.iter());
            let mut minimum = 0;
            let mut natural = 0;
            for child in children.filter(|child| child.is_visible()) {
                let (child_minimum, child_natural, _, _) = child.measure(orientation, for_size);
                if orientation == gtk4::Orientation::Horizontal {
                    minimum = minimum.max(child_minimum);
                    natural = natural.max(child_natural);
                } else {
                    minimum += child_minimum;
                    natural += child_natural;
                }
            }
            if orientation == gtk4::Orientation::Vertical
                && header.is_some()
                && content.is_some_and(|content| content.is_visible())
            {
                minimum += self.spacing.get();
                natural += self.spacing.get();
            }
            (minimum, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let header = self.visible_header();
            let mut top = 0;
            if let Some(header) = &header {
                let header_height = header.measure(gtk4::Orientation::Vertical, width).1;
                let offset = if self.is_header_sticky.get() {
                    self.offscreen_height()
                        .unwrap_or(0.0)
                        .clamp(0.0, f64::from((height - header_height).max(0)))
                        .round()
                } else {
                    0.0
                };
                header.allocate(width, header_height, -1, Some(translation(offset)));
                top = header_height + self.spacing.get();
            }
            if let Some(content) = self.content.borrow().as_ref()
                && content.is_visible()
            {
                content.allocate(
                    width,
                    (height - top).max(0),
                    -1,
                    Some(translation(f64::from(top))),
                );
            }
        }

        fn focus(&self, direction: gtk4::DirectionType) -> bool {
            let is_tab = matches!(
                direction,
                gtk4::DirectionType::TabForward | gtk4::DirectionType::TabBackward
            );
            if !is_tab {
                return self.parent_focus(direction);
            }
            let mut focus_order: Vec<gtk4::Widget> = self
                .header
                .borrow()
                .iter()
                .chain(self.content.borrow().iter())
                .cloned()
                .collect();
            if direction == gtk4::DirectionType::TabBackward {
                focus_order.reverse();
            }
            let focus_child = self.obj().focus_child();
            let rest = match focus_child
                .and_then(|focus_child| focus_order.iter().position(|child| *child == focus_child))
            {
                Some(index) if focus_order[index].child_focus(direction) => return true,
                Some(index) => &focus_order[index + 1..],
                None => &focus_order[..],
            };
            rest.iter().any(|child| child.child_focus(direction))
        }
    }

    impl StickySection {
        fn visible_header(&self) -> Option<gtk4::Widget> {
            self.header
                .borrow()
                .clone()
                .filter(|header| header.is_visible())
        }

        fn viewport(&self) -> Option<gtk4::Viewport> {
            self.obj()
                .ancestor(gtk4::Viewport::static_type())
                .and_downcast::<gtk4::Viewport>()
        }

        fn offscreen_height(&self) -> Option<f64> {
            let top = self
                .viewport()?
                .compute_point(&*self.obj(), &graphene::Point::zero())?;
            Some(f64::from(top.y()))
        }

        fn follow_scroll(&self) {
            if self.is_header_sticky.get() {
                self.obj().queue_allocate();
            }
        }
    }
}

glib::wrapper! {
    pub struct StickySection(ObjectSubclass<imp::StickySection>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl StickySection {
    pub fn new(spacing: i32) -> Self {
        let section: Self = glib::Object::new();
        section.imp().spacing.set(spacing);
        section
    }

    pub fn from_content(content: &impl IsA<gtk4::Widget>) -> Option<Self> {
        let section = content.parent().and_downcast::<Self>()?;
        let is_content = section.imp().content.borrow().as_ref() == Some(content.upcast_ref());
        is_content.then_some(section)
    }

    pub fn header(&self) -> Option<gtk4::Widget> {
        self.imp().header.borrow().clone()
    }

    pub fn set_content(&self, content: &impl IsA<gtk4::Widget>) {
        content.set_parent(self);
        self.imp().content.replace(Some(content.clone().upcast()));
    }

    pub fn set_header(&self, header: &impl IsA<gtk4::Widget>) {
        header.set_parent(self);
        self.imp().header.replace(Some(header.clone().upcast()));
    }

    pub fn pin_header(&self) {
        self.imp().is_header_sticky.set(true);
        if let Some(header) = self.header() {
            header.add_css_class(STICKY_CLASS);
        }
    }
}

fn translation(y: f64) -> gsk::Transform {
    gsk::Transform::new().translate(&graphene::Point::new(0.0, y as f32))
}
