use gtk4::prelude::*;
use std::any::Any;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use super::{ACTION_NAMES, Firewall, NOTE_START};
use crate::core::i18n::{tr, trf};
use crate::core::tools;
use crate::panels::settings::content::{Context, Page};
use crate::platform::network::firewall::{self, Rule};
use crate::ui::theme::pixel_size;
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::ripple::RippleButton;
use crate::ui::widgets::layout::centered::Centered;
use crate::ui::widgets::layout::row::Row;

const RULE_HEIGHT: i32 = 48;
const RULE_START: i32 = 12;
const RULE_END: i32 = 6;
const RULE_SPACING: i32 = 10;
const REMOVE_SIZE: i32 = 32;
const REMOVE_ICON: f64 = 20.0;

struct Rules {
    page: Weak<Page>,
    firewall: Rc<Firewall>,
    problem_label: gtk4::Label,
    list: gtk4::Box,
    remove_tips: RefCell<Vec<Box<dyn Any>>>,
    last_rules: RefCell<Option<Vec<Rule>>>,
}

impl Rules {
    fn refresh(self: &Rc<Self>) {
        let message = self.firewall.problem.borrow().clone();
        self.problem_label.set_visible(message.is_some());
        self.problem_label
            .set_text(message.as_deref().unwrap_or_default());
        self.fill();
    }

    fn fill(self: &Rc<Self>) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let rules = self.firewall.state.borrow().rules.clone();
        if self.last_rules.borrow().as_ref() == Some(&rules) {
            return;
        }
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let mut remove_tips: Vec<Box<dyn Any>> = Vec::new();
        if rules.is_empty() {
            let empty_label = text::styled(&tr("No rules yet"));
            text::set_color(&empty_label, "colSubtext");
            empty_label.set_xalign(0.0);
            empty_label.set_margin_start(NOTE_START);
            self.list.append(&empty_label);
        }
        for rule in &rules {
            let card = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            card.add_css_class("settings-row-card");
            card.set_size_request(-1, RULE_HEIGHT);
            let content = Row::new(RULE_SPACING);
            content.set_margin_start(RULE_START);
            content.set_margin_end(RULE_END);
            content.set_hexpand(true);
            let lines = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            lines.set_hexpand(true);
            lines.set_valign(gtk4::Align::Center);
            let title = text::styled(&format_title(rule));
            text::set_color(&title, "colOnLayer2");
            title.set_xalign(0.0);
            title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            lines.append(&Centered::filling_width(&title));
            let detail = text::styled_sized(&format_detail(rule), pixel_size::SMALLER);
            text::set_color(&detail, "colSubtext");
            detail.set_xalign(0.0);
            detail.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            lines.append(&Centered::filling_width(&detail));
            content.append(&lines);
            let remove_button = RippleButton::new(&page.theme);
            remove_button.set_radius(REMOVE_SIZE as f64 / 2.0);
            remove_button.set_size_request(REMOVE_SIZE, REMOVE_SIZE);
            remove_button.set_valign(gtk4::Align::Center);
            let symbol = text::symbol("remove", REMOVE_ICON);
            text::set_color(&symbol, "colOnLayer2");
            remove_button.set_content(&Centered::integral(&symbol), 0, 0);
            remove_button.connect_clicked({
                let firewall = Rc::downgrade(&self.firewall);
                let rule = rule.clone();
                move |_| {
                    if let Some(firewall) = firewall.upgrade() {
                        let rule = rule.clone();
                        firewall.run(async move { firewall::delete(&rule).await });
                    }
                }
            });
            content.append(&remove_button);
            remove_tips.push(Box::new(page.unkept_tip(&remove_button, &tr("Remove"))));
            card.append(&content);
            self.list.append(&card);
        }
        self.remove_tips.replace(remove_tips);
        self.last_rules.replace(Some(rules));
    }
}

pub(super) fn format_title(rule: &Rule) -> String {
    let action = firewall::ACTIONS
        .iter()
        .position(|action| *action == rule.action)
        .map(|index| tr(ACTION_NAMES[index]))
        .unwrap_or_else(|| rule.action.clone());
    let target = if !rule.application.is_empty() {
        rule.application.clone()
    } else if rule.port.is_empty() {
        tr("every port")
    } else if rule.protocol == "any" {
        rule.port.replace(':', "–")
    } else {
        format!("{}/{}", rule.port.replace(':', "–"), rule.protocol)
    };
    format!("{action} {target}")
}

fn format_detail(rule: &Rule) -> String {
    let source = if rule.from.is_empty() {
        tr("from anywhere")
    } else {
        trf("from %1", &[&rule.from])
    };
    if rule.comment.is_empty() {
        source
    } else {
        format!("{source} · {}", rule.comment)
    }
}

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let section = page.section("", "");
    if !page.tools_notice(
        &section,
        &[&tools::UFW],
        &tr("the firewall cannot be set up"),
    ) {
        return page;
    }
    let problem_label = text::styled("");
    text::set_color(&problem_label, "colError");
    problem_label.set_xalign(0.0);
    problem_label.set_wrap(true);
    problem_label.set_margin_start(NOTE_START);
    problem_label.set_visible(false);
    section.append(&problem_label);
    let list = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    section.append(&list);
    let firewall = Firewall::find_or_create(context);
    let rules = Rc::new(Rules {
        page: Rc::downgrade(&page),
        firewall: firewall.clone(),
        problem_label,
        list,
        remove_tips: RefCell::new(Vec::new()),
        last_rules: RefCell::new(None),
    });
    firewall.listen({
        let rules = Rc::downgrade(&rules);
        move || {
            if let Some(rules) = rules.upgrade() {
                rules.refresh();
            }
        }
    });
    rules.refresh();
    page.keep(rules);
    page
}
