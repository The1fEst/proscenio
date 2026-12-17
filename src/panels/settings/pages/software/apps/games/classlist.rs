use gtk4::prelude::*;
use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use super::{ClassList, DISABLED_OPACITY, Editor};
use crate::core::i18n::tr;
use crate::panels::settings::content::{Context, Page};
use crate::panels::settings::pages::software::apps::windowrules::{
    build_class_add_button, build_class_card, build_class_field,
};
use crate::platform::hyprland::gamerules;
use crate::ui::widgets::display::text;
use crate::ui::widgets::layout::centered::Centered;

const NOTE_START: i32 = 8;

pub fn build(context: &Context, list: ClassList) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let editor = Rc::new(Editor::default());
    let section = page.section("", "");
    let tip_label = text::styled(&list.tip());
    text::set_color(&tip_label, "colSubtext");
    tip_label.set_xalign(0.0);
    tip_label.set_wrap(true);
    tip_label.set_margin_start(NOTE_START);
    section.append(&tip_label);
    let field = build_class_field(&page, context, &section);
    build_class_add_button(&page, &section, &field, &tr("Add"), {
        let editor = Rc::downgrade(&editor);
        move |class| {
            if let Some(editor) = editor.upgrade() {
                editor.change_classes(list, |classes| {
                    if !classes.iter().any(|entry| entry == class) {
                        classes.push(class.to_owned());
                    }
                });
            }
        }
    });
    let rows = gtk4::Box::new(gtk4::Orientation::Vertical, section.spacing());
    section.append(&rows);
    let root = Page::subsection_root(&section);
    let remove_tips: Rc<RefCell<Vec<Box<dyn Any>>>> = Rc::default();
    let show = {
        let page = Rc::downgrade(&page);
        let editor = Rc::downgrade(&editor);
        move || {
            let (Some(page), Some(editor)) = (page.upgrade(), editor.upgrade()) else {
                return;
            };
            if list.is_game_rule() {
                let is_enabled = gamerules::read().is_enabled;
                root.set_sensitive(is_enabled);
                root.set_opacity(if is_enabled { 1.0 } else { DISABLED_OPACITY });
            }
            while let Some(child) = rows.first_child() {
                rows.remove(&child);
            }
            let classes = list.read();
            if classes.is_empty() {
                let empty_label = text::styled(&tr("None"));
                text::set_color(&empty_label, "colSubtext");
                let empty_box = Centered::new(&empty_label);
                empty_box.set_halign(gtk4::Align::Start);
                empty_box.set_margin_start(NOTE_START);
                rows.append(&empty_box);
            }
            let mut tips: Vec<Box<dyn Any>> = Vec::new();
            for class in classes {
                let (card, tip) = build_class_card(&page, &class, None, {
                    let editor = Rc::downgrade(&editor);
                    let class = class.clone();
                    move || {
                        if let Some(editor) = editor.upgrade() {
                            editor.change_classes(list, |classes| {
                                classes.retain(|entry| *entry != class);
                            });
                        }
                    }
                });
                rows.append(&card);
                tips.push(tip);
            }
            remove_tips.replace(tips);
        }
    };
    show();
    editor.connect_changed(show);
    page.keep(context.services.steam_game_detector.subscribe({
        let editor = Rc::downgrade(&editor);
        move || {
            if let Some(editor) = editor.upgrade() {
                editor.notify();
            }
        }
    }));
    page.keep(editor);
    page
}
