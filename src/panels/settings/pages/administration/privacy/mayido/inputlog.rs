use gtk4::prelude::*;
use std::rc::Rc;

use super::watcher::Update;
use super::{NOTE_START, prepare, show_failure};
use crate::panels::settings::content::{Context, Page};
use crate::ui::widgets::display::text;

struct Log {
    banner: gtk4::Label,
    label: gtk4::Label,
}

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let Some((banner, watcher)) = prepare(context, &page) else {
        return page;
    };

    let section = page.section("", "");
    let label = text::styled(&watcher.log_text());
    text::set_color(&label, "colSubtext");
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_selectable(true);
    label.set_margin_start(NOTE_START);
    section.append(&label);

    let panel = Rc::new(Log { banner, label });
    watcher.listen({
        let this = Rc::downgrade(&panel);
        let watcher = Rc::downgrade(&watcher);
        move |update| {
            let Some(this) = this.upgrade() else {
                return;
            };
            match update {
                Update::LogChanged => {
                    if let Some(watcher) = watcher.upgrade() {
                        this.label.set_text(&watcher.log_text());
                    }
                }
                Update::GrantsChanged => {}
                Update::Failure(failure) => show_failure(&this.banner, Some(failure)),
            }
        }
    });
    page.root.connect_map({
        let watcher = Rc::downgrade(&watcher);
        move |_| {
            if let Some(watcher) = watcher.upgrade() {
                watcher.start();
            }
        }
    });
    page.keep(panel);
    page
}
