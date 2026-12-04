use super::meeting::find_meeting_url;
use super::recurrence::Rule;
use super::time::{Time, parse_duration};
use crate::core::icalendar::{self, Component, Property};

pub const NOTE_URL_PREFIX: &str = "proscenio://note/";

pub struct Event {
    pub uid: String,
    pub summary: String,
    pub location: String,
    pub note_id: Option<u64>,
    pub meeting_url: Option<String>,
    pub start: Time,
    pub end: Option<Time>,
    pub duration: Option<i64>,
    pub rule: Option<Rule>,
    pub exceptions: Vec<Time>,
    pub extra_starts: Vec<Time>,
    pub recurrence_id: Option<Time>,
    pub is_cancelled: bool,
}

impl Event {
    fn from_component(component: &Component) -> Option<Event> {
        let read_text = |name: &str| {
            component
                .property(name)
                .map(Property::text)
                .unwrap_or_default()
        };
        let recurrence_id = component.property("RECURRENCE-ID").and_then(Time::parse);
        let is_cancelled = read_text("STATUS").eq_ignore_ascii_case("CANCELLED");
        if is_cancelled && recurrence_id.is_none() {
            return None;
        }
        let read_times = |name: &str| -> Vec<Time> {
            component
                .properties_named(name)
                .flat_map(|property| {
                    property.value.split(',').filter_map(|piece| {
                        Time::parse(&Property {
                            value: piece.to_owned(),
                            parameters: property.parameters.clone(),
                            ..Property::default()
                        })
                    })
                })
                .collect()
        };
        let note_id = read_note_id(component);
        let meeting_url = match note_id {
            Some(_) => None,
            None => find_meeting_url(&[
                &read_text("X-GOOGLE-CONFERENCE"),
                &read_text("URL"),
                &read_text("LOCATION"),
                &read_text("DESCRIPTION"),
            ]),
        };
        Some(Event {
            uid: read_text("UID"),
            summary: read_text("SUMMARY"),
            location: read_text("LOCATION"),
            note_id,
            meeting_url,
            start: match component.property("DTSTART") {
                Some(property) => Time::parse(property)?,
                None if is_cancelled => recurrence_id.clone()?,
                None => return None,
            },
            end: component.property("DTEND").and_then(Time::parse),
            duration: component
                .property("DURATION")
                .and_then(|property| parse_duration(&property.value)),
            rule: component
                .property("RRULE")
                .map(|property| Rule::parse(&property.value)),
            exceptions: read_times("EXDATE"),
            extra_starts: read_times("RDATE"),
            recurrence_id,
            is_cancelled,
        })
    }
}

fn read_note_id(component: &Component) -> Option<u64> {
    component
        .property("X-PROSCENIO-NOTE")
        .and_then(|property| property.value.trim().parse().ok())
        .or_else(|| {
            component
                .property("URL")?
                .value
                .trim()
                .strip_prefix(NOTE_URL_PREFIX)?
                .parse()
                .ok()
        })
}

pub fn parse_events(text: &str) -> Vec<Event> {
    icalendar::parse(text)
        .iter()
        .flat_map(|root| root.find_all("VEVENT"))
        .filter_map(Event::from_component)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::time::Frame;
    use super::*;

    #[test]
    fn a_calendar_object_gives_its_events_with_unescaped_text() {
        let events = parse_events(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:one@example\r\n\
             SUMMARY:Sync\\, weekly\r\nLOCATION:Room 4\\nFloor 2\r\n\
             DTSTART;TZID=Europe/Berlin:20261104T100000\r\n\
             DTEND;TZID=Europe/Berlin:20261104T110000\r\n\
             RRULE:FREQ=WEEKLY;BYDAY=WE\r\n\
             EXDATE;TZID=Europe/Berlin:20261111T100000,20261118T100000\r\n\
             EXDATE;TZID=Europe/Berlin:20261125T100000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        );
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.uid, "one@example");
        assert_eq!(event.summary, "Sync, weekly");
        assert_eq!(event.location, "Room 4\nFloor 2");
        assert_eq!(event.start.frame, Frame::Zone("Europe/Berlin".into()));
        assert_eq!(event.end.as_ref().unwrap().wall - event.start.wall, 3600);
        assert!(event.rule.is_some());
        assert_eq!(event.exceptions.len(), 3);
    }

    #[test]
    fn the_note_comes_from_its_property_or_else_from_the_proscenio_url() {
        let events = parse_events(
            "BEGIN:VEVENT\nUID:a\nDTSTART:20261104\nX-PROSCENIO-NOTE:7\nURL:proscenio://note/9\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:b\nDTSTART:20261104\nURL:proscenio://note/12\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:c\nDTSTART:20261104\nURL:https://example.com/note/3\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:d\nDTSTART:20261104\nX-PROSCENIO-NOTE:x\nEND:VEVENT\n",
        );
        let ids: Vec<Option<u64>> = events.iter().map(|event| event.note_id).collect();
        assert_eq!(ids, [Some(7), Some(12), None, None]);
    }

    #[test]
    fn a_meeting_link_comes_from_the_first_of_conference_url_location_and_description() {
        let meeting_url_of = |properties: &str| {
            let text = format!("BEGIN:VEVENT\nUID:a\nDTSTART:20261104\n{properties}END:VEVENT\n");
            parse_events(&text).remove(0).meeting_url
        };
        assert_eq!(
            meeting_url_of(
                "DESCRIPTION:https://meet.jit.si/Fourth\nLOCATION:https://zoom.us/j/3\n\
                 URL:https://teams.live.com/meet/2\nX-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\n"
            )
            .as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(
            meeting_url_of("URL:https://example.com/info\nLOCATION:https://us02web.zoom.us/j/3\n")
                .as_deref(),
            Some("https://us02web.zoom.us/j/3")
        );
        assert_eq!(
            meeting_url_of("DESCRIPTION:Dial in\\nhttps://meet.jit.si/Fourth\\n\n").as_deref(),
            Some("https://meet.jit.si/Fourth")
        );
        assert_eq!(
            meeting_url_of("LOCATION:Room 4\nURL:https://example.com\n"),
            None
        );
    }

    #[test]
    fn a_note_event_has_no_meeting_link() {
        let events = parse_events(
            "BEGIN:VEVENT\nUID:a\nDTSTART:20261104\nURL:proscenio://note/9\nDESCRIPTION:call https://meet.jit.si/Fourth\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:b\nDTSTART:20261104\nX-PROSCENIO-NOTE:9\nLOCATION:https://zoom.us/j/3\nEND:VEVENT\n",
        );
        assert_eq!(events[0].meeting_url, None);
        assert_eq!(events[1].meeting_url, None);
    }

    #[test]
    fn a_cancelled_override_is_kept_to_remove_its_instance() {
        let events = parse_events(
            "BEGIN:VEVENT\nUID:a\nSTATUS:CANCELLED\nRECURRENCE-ID:20261111T100000Z\nEND:VEVENT",
        );
        assert_eq!(events.len(), 1);
        assert!(events[0].is_cancelled);
        assert_eq!(events[0].recurrence_id, Some(events[0].start.clone()));
    }

    #[test]
    fn bare_events_parse_and_cancelled_or_undated_ones_are_dropped() {
        let events = parse_events(
            "BEGIN:VEVENT\nUID:a\nDTSTART;VALUE=DATE:20261104\nDTEND;VALUE=DATE:20261106\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:b\nSTATUS:CANCELLED\nDTSTART:20261104T100000Z\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:c\nSUMMARY:No start\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:d\nDTSTART:20261104T100000Z\nDURATION:PT45M\nRECURRENCE-ID:20261111T100000Z\nEND:VEVENT\n",
        );
        let uids: Vec<&str> = events.iter().map(|event| event.uid.as_str()).collect();
        assert_eq!(uids, ["a", "d"]);
        assert!(events[0].start.is_date());
        assert_eq!(events[1].duration, Some(2700));
        assert!(events[1].recurrence_id.is_some());
    }
}
