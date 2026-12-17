pub mod rulelist;

use gtk4::glib;
use gtk4::prelude::*;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use crate::core::i18n::tr;
use crate::core::tools;
use crate::panels::settings::content::{Choice, Context, Page, Style};
use crate::platform::network::firewall::{self, Rule, State};
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::selection::Selection;
use crate::ui::widgets::input::textfield::TextField;

const OWNER: &str = "firewall";
const NOTE_START: i32 = 8;
const BUTTON_TOP: i32 = 4;
const ACTION_NAMES: [&str; 4] = ["Allow", "Deny", "Reject", "Limit"];
const PROTOCOL_NAMES: [&str; 3] = ["TCP and UDP", "TCP", "UDP"];
const POLICY_NAMES: [&str; 3] = ["Block", "Refuse", "Allow"];

struct Firewall {
    state: RefCell<State>,
    is_busy: Cell<bool>,
    problem: RefCell<Option<String>>,
    on_changed: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Firewall {
    fn find_or_create(context: &Context) -> Rc<Firewall> {
        let existing_firewall = context
            .shared
            .borrow()
            .as_ref()
            .and_then(|(_, shared)| shared.clone().downcast::<Firewall>().ok());
        if let Some(firewall) = existing_firewall {
            if !firewall.is_busy.get() {
                firewall.state.replace(firewall::read());
                firewall.problem.replace(None);
            }
            return firewall;
        }
        let firewall = Rc::new(Firewall {
            state: RefCell::new(firewall::read()),
            is_busy: Cell::new(false),
            problem: RefCell::new(None),
            on_changed: RefCell::new(None),
        });
        context.shared.replace(Some((OWNER, firewall.clone())));
        firewall
    }

    fn listen(&self, listener: impl Fn() + 'static) {
        self.on_changed.replace(Some(Rc::new(listener)));
    }

    fn announce(&self) {
        let on_changed = self.on_changed.borrow().clone();
        if let Some(on_changed) = on_changed {
            on_changed();
        }
    }

    fn run(self: &Rc<Self>, call: impl Future<Output = Result<(), String>> + 'static) {
        if self.is_busy.replace(true) {
            return;
        }
        self.problem.replace(None);
        self.announce();
        let firewall = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = call.await;
            if let Some(firewall) = firewall.upgrade() {
                firewall.is_busy.set(false);
                firewall.problem.replace(result.err());
                firewall.state.replace(firewall::read());
                firewall.announce();
            }
        });
    }
}

fn choices(names: &[&str], values: &[&str]) -> Vec<Choice> {
    names
        .iter()
        .zip(values)
        .map(|(name, value)| Choice {
            label: tr(name),
            icon: "",
            value: Value::from(*value),
        })
        .collect()
}

fn summarize(rules: &[Rule]) -> String {
    if rules.is_empty() {
        return tr("No rules yet");
    }
    let titles: Vec<String> = rules.iter().map(rulelist::format_title).collect();
    titles.join(", ")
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
    let firewall = Firewall::find_or_create(context);
    let firewall_switch = page.switch(&section, "shield", &tr("Firewall"), {
        let firewall = Rc::downgrade(&firewall);
        move |is_on| {
            if let Some(firewall) = firewall.upgrade() {
                let verb = if is_on { "enable" } else { "disable" };
                firewall.run(async move { firewall::request(vec![verb.to_owned()]).await });
            }
        }
    });
    firewall_switch.bind({
        let firewall = Rc::downgrade(&firewall);
        move || {
            firewall
                .upgrade()
                .is_some_and(|firewall| firewall.state.borrow().is_enabled)
        }
    });
    let incoming_section = page.subsection(
        &section,
        &tr("Incoming connections no rule allows"),
        &tr("Block drops them silently, Refuse tells the other side they were turned away"),
    );
    let policy_selection = page.selection_of(
        &incoming_section,
        choices(&POLICY_NAMES, &firewall::POLICIES),
        &[],
        {
            let firewall = Rc::downgrade(&firewall);
            move || {
                Value::from(
                    firewall
                        .upgrade()
                        .map(|firewall| firewall.state.borrow().incoming.clone())
                        .unwrap_or_default(),
                )
            }
        },
        {
            let firewall = Rc::downgrade(&firewall);
            move |value| {
                if let Some(firewall) = firewall.upgrade() {
                    let policy = value.as_str().unwrap_or("deny").to_owned();
                    firewall.run(async move {
                        firewall::request(vec!["default".to_owned(), policy]).await
                    });
                }
            }
        },
    );
    let problem_label = text::styled("");
    text::set_color(&problem_label, "colError");
    problem_label.set_xalign(0.0);
    problem_label.set_wrap(true);
    problem_label.set_margin_start(NOTE_START);
    problem_label.set_visible(false);
    section.append(&problem_label);

    let add_section = page.section("add_moderator", &tr("Add a rule"));
    let selected_action = Rc::new(RefCell::new("allow".to_owned()));
    let action_group = page.subsection(
        &add_section,
        &tr("Action"),
        &tr("Limit allows a connection but refuses an address that opens six or more within 30 seconds"),
    );
    let action_selection = selection(
        &page,
        &action_group,
        choices(&ACTION_NAMES, &firewall::ACTIONS),
        &selected_action,
    );
    let selected_protocol = Rc::new(RefCell::new("tcp".to_owned()));
    let protocol_group = page.subsection(&add_section, &tr("Protocol"), "");
    let protocol_selection = selection(
        &page,
        &protocol_group,
        choices(&PROTOCOL_NAMES, &firewall::PROTOCOLS),
        &selected_protocol,
    );
    let add_field = |label: &str| {
        let field = TextField::new(&page.theme, Style::Outlined, label);
        field.root.set_hexpand(true);
        add_section.append(&field.root);
        page.keep(field.clone());
        field
    };
    let port_field = add_field(&tr("Port, range or list, such as 22, 6000:6007 or 80,443"));
    let from_field = add_field(&tr("From (empty is anywhere), such as 192.168.1.0/24"));
    let comment_field = add_field(&tr("Comment"));
    let (add_button, _) = page.icon_button("add", true, &tr("Add rule"), {
        let firewall = Rc::downgrade(&firewall);
        let (port_field, from_field, comment_field) = (
            Rc::downgrade(&port_field),
            Rc::downgrade(&from_field),
            Rc::downgrade(&comment_field),
        );
        let (selected_action, selected_protocol) =
            (selected_action.clone(), selected_protocol.clone());
        move || {
            let (Some(firewall), Some(port_field), Some(from_field), Some(comment_field)) = (
                firewall.upgrade(),
                port_field.upgrade(),
                from_field.upgrade(),
                comment_field.upgrade(),
            ) else {
                return;
            };
            let rule = Rule {
                action: selected_action.borrow().clone(),
                protocol: selected_protocol.borrow().clone(),
                port: normalize_ports(&port_field.text()),
                from: from_field.text().trim().to_owned(),
                application: String::new(),
                comment: comment_field.text().trim().to_owned(),
            };
            if let Err(message) = firewall::check(&rule) {
                firewall.problem.replace(Some(message));
                firewall.announce();
                return;
            }
            let fields = [&port_field, &from_field, &comment_field]
                .map(|field| (Rc::downgrade(field), field.text()));
            firewall.run(async move {
                let result = firewall::add(&rule).await;
                if result.is_ok() {
                    for (field, submitted_text) in &fields {
                        if let Some(field) = field
                            .upgrade()
                            .filter(|field| field.text() == *submitted_text)
                        {
                            field.set_text("");
                        }
                    }
                }
                result
            });
        }
    });
    add_button.set_margin_top(BUTTON_TOP);
    add_section.append(&add_button);
    let add_problem_label = text::styled("");
    text::set_color(&add_problem_label, "colError");
    add_problem_label.set_xalign(0.0);
    add_problem_label.set_wrap(true);
    add_problem_label.set_margin_start(NOTE_START);
    add_problem_label.set_visible(false);
    add_section.append(&add_problem_label);

    let links_section = page.section("", "");
    let rules_summary_label = page.link_row(
        &links_section,
        "rule",
        &tr("Rules"),
        &tr("No rules yet"),
        context.subpage_opener("firewallrules"),
    );

    firewall.listen({
        let firewall = Rc::downgrade(&firewall);
        let policy_selection = Rc::downgrade(&policy_selection);
        let firewall_switch = Rc::downgrade(&firewall_switch);
        let add_button = add_button.downgrade();
        let rules_summary_label = rules_summary_label.downgrade();
        move || {
            let (
                Some(firewall),
                Some(policy_selection),
                Some(firewall_switch),
                Some(add_button),
                Some(rules_summary_label),
            ) = (
                firewall.upgrade(),
                policy_selection.upgrade(),
                firewall_switch.upgrade(),
                add_button.upgrade(),
                rules_summary_label.upgrade(),
            )
            else {
                return;
            };
            rules_summary_label.set_text(&summarize(&firewall.state.borrow().rules));
            let is_busy = firewall.is_busy.get();
            firewall_switch.refresh();
            firewall_switch.set_enabled(!is_busy);
            add_button.set_sensitive(!is_busy);
            policy_selection.set_current(&Value::from(firewall.state.borrow().incoming.clone()));
            let message = firewall.problem.borrow().clone();
            for label in [&problem_label, &add_problem_label] {
                label.set_visible(message.is_some());
                label.set_text(message.as_deref().unwrap_or_default());
            }
        }
    });
    firewall.announce();
    page.keep(action_selection);
    page.keep(protocol_selection);
    page.keep(firewall);
    page
}

fn selection(
    page: &Page,
    parent: &gtk4::Box,
    choices: Vec<Choice>,
    selected_value: &Rc<RefCell<String>>,
) -> Rc<Selection> {
    let selection_slot: Rc<RefCell<Option<Weak<Selection>>>> = Rc::default();
    let selection = Selection::new(&page.theme, choices, {
        let selected_value = selected_value.clone();
        let selection_slot = selection_slot.clone();
        move |value| {
            selected_value.replace(value.as_str().unwrap_or_default().to_owned());
            if let Some(selection) = selection_slot.borrow().as_ref().and_then(Weak::upgrade) {
                selection.set_current(&value);
            }
        }
    });
    selection.set_current(&Value::from(selected_value.borrow().clone()));
    selection_slot.replace(Some(Rc::downgrade(&selection)));
    parent.append(&selection.root);
    selection
}

fn normalize_ports(text: &str) -> String {
    text.split(',')
        .map(|part| part.split(':').map(str::trim).collect::<Vec<_>>().join(":"))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_lose_the_spaces_around_separators_but_not_between_numbers() {
        assert_eq!(
            normalize_ports(" 80, 443 ,6000 : 6007 "),
            "80,443,6000:6007"
        );
        assert_eq!(normalize_ports("80 443"), "80 443");
        let rule = Rule {
            action: "allow".to_owned(),
            protocol: "tcp".to_owned(),
            port: normalize_ports("22 80"),
            ..Rule::default()
        };
        assert!(firewall::check(&rule).is_err());
    }

    #[test]
    fn the_summary_lists_the_rule_titles_or_says_there_are_none() {
        let rules = [
            Rule {
                action: "allow".to_owned(),
                protocol: "tcp".to_owned(),
                port: "22".to_owned(),
                ..Rule::default()
            },
            Rule {
                action: "deny".to_owned(),
                protocol: "any".to_owned(),
                port: "80:90".to_owned(),
                ..Rule::default()
            },
        ];
        assert_eq!(summarize(&rules), "Allow 22/tcp, Deny 80–90");
        assert_eq!(summarize(&[]), tr("No rules yet"));
    }
}
