use gtk4::prelude::*;
use std::any::Any;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use super::{build_class_card, summary};
use crate::core::i18n::tr;
use crate::panels::settings::content::{Context, Page};
use crate::platform::hyprland::hypr;
use crate::platform::hyprland::windowrules;
use crate::ui::widgets::display::text;
use crate::ui::widgets::layout::centered::Centered;

const EMPTY_START: i32 = 8;

struct Rules {
    page: Weak<Page>,
    list: gtk4::Box,
    empty_box: Centered,
    remove_tips: RefCell<Vec<Box<dyn Any>>>,
}

impl Rules {
    fn reload(self: &Rc<Self>) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let rules = windowrules::read();
        self.empty_box.set_visible(rules.is_empty());
        let mut child = self.empty_box.next_sibling();
        while let Some(widget) = child {
            child = widget.next_sibling();
            self.list.remove(&widget);
        }
        let mut remove_tips: Vec<Box<dyn Any>> = Vec::new();
        for rule in rules {
            let (card, remove_tip) = build_class_card(&page, &rule.class, Some(&summary(&rule)), {
                let rules = Rc::downgrade(self);
                let (class, rule_name) = (rule.class.clone(), rule.rule.clone());
                move || {
                    let _ = windowrules::remove(&class, &rule_name);
                    hypr::request("reload");
                    if let Some(rules) = rules.upgrade() {
                        rules.reload();
                    }
                }
            });
            remove_tips.push(remove_tip);
            self.list.append(&card);
        }
        self.remove_tips.replace(remove_tips);
    }
}

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let list = page.section("", "");
    let empty_label = text::styled(&tr("No rules yet"));
    text::set_color(&empty_label, "colSubtext");
    let empty_box = Centered::new(&empty_label);
    empty_box.set_halign(gtk4::Align::Start);
    empty_box.set_margin_start(EMPTY_START);
    list.append(&empty_box);
    let rules = Rc::new(Rules {
        page: Rc::downgrade(&page),
        list,
        empty_box,
        remove_tips: RefCell::new(Vec::new()),
    });
    rules.reload();
    page.keep(rules);
    page
}
