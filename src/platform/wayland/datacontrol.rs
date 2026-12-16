use gtk4::glib;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{self, PipeReader};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::rc::Rc;
use wayland_client::backend::ObjectId;
use wayland_client::globals::GlobalListContents;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop, event_created_child,
    globals,
};

use crate::platform::wayland::readable;

pub mod protocol {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/ext-data-control-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/ext-data-control-v1.xml");
}

use protocol::ext_data_control_device_v1::{self, ExtDataControlDeviceV1};
use protocol::ext_data_control_manager_v1::ExtDataControlManagerV1;
use protocol::ext_data_control_offer_v1::{self, ExtDataControlOfferV1};
use protocol::ext_data_control_source_v1::{self, ExtDataControlSourceV1};

pub struct SelectionOffer {
    pub mime_types: Vec<String>,
    offer: ExtDataControlOfferV1,
    connection: Connection,
}

impl SelectionOffer {
    pub fn request(&self, mime_type: &str) -> io::Result<PipeReader> {
        let (reader, writer) = io::pipe()?;
        self.offer.receive(mime_type.to_owned(), writer.as_fd());
        let _ = self.connection.flush();
        match self.connection.backend().last_error() {
            Some(error) => Err(io::Error::other(error)),
            None => Ok(reader),
        }
    }
}

impl Drop for SelectionOffer {
    fn drop(&mut self) {
        self.offer.destroy();
        let _ = self.connection.flush();
    }
}

pub enum SelectionEvent {
    Offered(SelectionOffer),
    Emptied,
    Requested {
        source_number: u64,
        mime_type: String,
        destination: OwnedFd,
    },
    Canceled {
        source_number: u64,
    },
    Disconnected,
}

#[derive(Default)]
struct State {
    offered_mime_types: HashMap<ObjectId, Vec<String>>,
    events: Vec<SelectionEvent>,
    has_finished: bool,
}

impl Dispatch<ExtDataControlDeviceV1, ()> for State {
    fn event(
        state: &mut State,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        connection: &Connection,
        _: &QueueHandle<State>,
    ) {
        use ext_data_control_device_v1::Event;
        match event {
            Event::DataOffer { id } => {
                state.offered_mime_types.insert(id.id(), Vec::new());
            }
            Event::Selection { id: Some(offer) } => {
                let mime_types = state
                    .offered_mime_types
                    .remove(&offer.id())
                    .unwrap_or_default();
                state.events.push(SelectionEvent::Offered(SelectionOffer {
                    mime_types,
                    offer,
                    connection: connection.clone(),
                }));
            }
            Event::Selection { id: None } => state.events.push(SelectionEvent::Emptied),
            Event::PrimarySelection { id: Some(offer) } => {
                state.offered_mime_types.remove(&offer.id());
                offer.destroy();
            }
            Event::PrimarySelection { id: None } => {}
            Event::Finished => state.has_finished = true,
        }
    }

    event_created_child!(State, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ExtDataControlOfferV1, ()> for State {
    fn event(
        state: &mut State,
        offer: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let ext_data_control_offer_v1::Event::Offer { mime_type } = event;
        if let Some(mime_types) = state.offered_mime_types.get_mut(&offer.id()) {
            mime_types.push(mime_type);
        }
    }
}

impl Dispatch<ExtDataControlSourceV1, u64> for State {
    fn event(
        state: &mut State,
        source: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        source_number: &u64,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let source_number = *source_number;
        state.events.push(match event {
            ext_data_control_source_v1::Event::Send { mime_type, fd } => {
                SelectionEvent::Requested {
                    source_number,
                    mime_type,
                    destination: fd,
                }
            }
            ext_data_control_source_v1::Event::Cancelled => {
                source.destroy();
                SelectionEvent::Canceled { source_number }
            }
        });
    }
}

delegate_noop!(State: ignore ExtDataControlManagerV1);
delegate_noop!(State: ignore WlSeat);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut State,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

pub struct SelectionDevice {
    connection: Connection,
    queue: RefCell<EventQueue<State>>,
    queue_handle: QueueHandle<State>,
    state: RefCell<State>,
    manager: ExtDataControlManagerV1,
    device: ExtDataControlDeviceV1,
    source: RefCell<Option<ExtDataControlSourceV1>>,
    source_count: Cell<u64>,
    on_event: Box<dyn Fn(SelectionEvent)>,
}

impl SelectionDevice {
    pub fn watch(
        connection: Connection,
        on_event: impl Fn(SelectionEvent) + 'static,
    ) -> Option<Rc<Self>> {
        let (globals, queue) = globals::registry_queue_init::<State>(&connection).ok()?;
        let queue_handle = queue.handle();
        let manager: ExtDataControlManagerV1 = globals.bind(&queue_handle, 1..=1, ()).ok()?;
        let seat: WlSeat = globals.bind(&queue_handle, 1..=1, ()).ok()?;
        let device = manager.get_data_device(&seat, &queue_handle, ());
        connection.flush().ok()?;
        let selection_device = Rc::new(SelectionDevice {
            queue: RefCell::new(queue),
            queue_handle,
            state: RefCell::default(),
            manager,
            device,
            source: RefCell::new(None),
            source_count: Cell::new(0),
            on_event: Box::new(on_event),
            connection,
        });
        let weak = Rc::downgrade(&selection_device);
        let fd = selection_device.connection.backend().poll_fd().as_raw_fd();
        readable::add_watch(fd, move || {
            weak.upgrade()
                .map_or(glib::ControlFlow::Break, |device| device.pump())
        });
        Some(selection_device)
    }

    pub fn offer(&self, mime_types: &[String]) -> u64 {
        let source_number = self.source_count.get() + 1;
        self.source_count.set(source_number);
        let source = self
            .manager
            .create_data_source(&self.queue_handle, source_number);
        for name in mime_types {
            source.offer(name.clone());
        }
        self.device.set_selection(Some(&source));
        let _ = self.connection.flush();
        self.source.replace(Some(source));
        source_number
    }

    pub fn withdraw_offer(&self) {
        if let Some(source) = self.source.take() {
            source.destroy();
        }
        let _ = self.connection.flush();
    }

    fn pump(&self) -> glib::ControlFlow {
        let mut flow = readable::pump(
            &self.connection,
            &mut self.queue.borrow_mut(),
            &mut self.state.borrow_mut(),
        );
        if self.state.borrow().has_finished {
            flow = glib::ControlFlow::Break;
        }
        let _ = self.connection.flush();
        let events = std::mem::take(&mut self.state.borrow_mut().events);
        for event in events {
            (self.on_event)(event);
        }
        if flow.is_break() {
            (self.on_event)(SelectionEvent::Disconnected);
        }
        flow
    }
}

impl Drop for SelectionDevice {
    fn drop(&mut self) {
        self.withdraw_offer();
        self.device.destroy();
        self.manager.destroy();
        let _ = self.connection.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::wayland::fakes::{FakeCompositor, FakeContent};
    use std::collections::VecDeque;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    struct Fixture {
        context: glib::MainContext,
        compositor: FakeCompositor,
        connection: Connection,
        device: Rc<SelectionDevice>,
        events: Rc<RefCell<VecDeque<SelectionEvent>>>,
    }

    impl Fixture {
        fn new() -> Self {
            let context = glib::MainContext::new();
            let compositor = FakeCompositor::new();
            let connection = compositor.connect();
            let events = Rc::<RefCell<VecDeque<SelectionEvent>>>::default();
            let device = context
                .with_thread_default(|| {
                    let events = events.clone();
                    SelectionDevice::watch(connection.clone(), move |event| {
                        events.borrow_mut().push_back(event);
                    })
                })
                .unwrap()
                .unwrap();
            Fixture {
                context,
                compositor,
                connection,
                device,
                events,
            }
        }

        fn wait_for_event(&self) -> SelectionEvent {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(event) = self.events.borrow_mut().pop_front() {
                    return event;
                }
                assert!(Instant::now() < deadline, "no event arrived");
                self.context.iteration(false);
                std::thread::yield_now();
            }
        }
    }

    #[test]
    fn a_copy_arrives_with_its_types_and_content_and_a_primary_selection_does_not() {
        let fixture = Fixture::new();
        assert!(matches!(fixture.wait_for_event(), SelectionEvent::Emptied));
        fixture.compositor.select_primary("text/primary");
        let html = FakeContent::Bytes(b"<b>".to_vec());
        let text = FakeContent::Bytes(b"text".to_vec());
        fixture
            .compositor
            .copy(&[("text/html", html), ("text/plain", text)]);
        let SelectionEvent::Offered(offer) = fixture.wait_for_event() else {
            panic!("a copy is an offer");
        };
        assert_eq!(offer.mime_types, ["text/html", "text/plain"]);
        let mut content = String::new();
        let mut reader = offer.request("text/plain").unwrap();
        reader.read_to_string(&mut content).unwrap();
        assert_eq!(content, "text");
        fixture.compositor.clear();
        assert!(matches!(fixture.wait_for_event(), SelectionEvent::Emptied));
    }

    #[test]
    fn an_offer_is_asked_for_its_content_until_another_copy_cancels_it() {
        let fixture = Fixture::new();
        assert!(matches!(fixture.wait_for_event(), SelectionEvent::Emptied));
        let offered_number = fixture.device.offer(&["text/plain".to_owned()]);
        let SelectionEvent::Offered(offer) = fixture.wait_for_event() else {
            panic!("the compositor announces the offer to its own client too");
        };
        assert_eq!(offer.mime_types, ["text/plain"]);
        let mut pasted_content = fixture.compositor.paste("text/plain");
        let SelectionEvent::Requested {
            source_number,
            mime_type,
            destination,
        } = fixture.wait_for_event()
        else {
            panic!("a paste asks for the content");
        };
        assert_eq!(
            (source_number, mime_type.as_str()),
            (offered_number, "text/plain")
        );
        std::fs::File::from(destination).write_all(b"text").unwrap();
        let mut content = String::new();
        pasted_content.read_to_string(&mut content).unwrap();
        assert_eq!(content, "text");

        fixture.compositor.copy(&[]);
        let SelectionEvent::Canceled { source_number } = fixture.wait_for_event() else {
            panic!("the offer is canceled first");
        };
        assert_eq!(source_number, offered_number);
        assert!(matches!(
            fixture.wait_for_event(),
            SelectionEvent::Offered(_)
        ));
        fixture.device.withdraw_offer();
        fixture.connection.roundtrip().unwrap();
        assert!(!fixture.compositor.is_empty(), "the other copy stays");

        fixture.device.offer(&["text/plain".to_owned()]);
        assert!(matches!(
            fixture.wait_for_event(),
            SelectionEvent::Offered(_)
        ));
        fixture.device.withdraw_offer();
        assert!(matches!(fixture.wait_for_event(), SelectionEvent::Emptied));
    }

    #[test]
    fn a_dropped_device_withdraws_its_offer_while_the_connection_stays_open() {
        let fixture = Fixture::new();
        fixture.device.offer(&["text/plain".to_owned()]);
        while !matches!(fixture.wait_for_event(), SelectionEvent::Offered(_)) {}
        assert!(!fixture.compositor.is_empty());
        let Fixture {
            compositor,
            connection,
            device,
            ..
        } = fixture;
        drop(device);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !compositor.is_empty() {
            assert!(Instant::now() < deadline, "the offer stays");
            std::thread::yield_now();
        }
        assert!(connection.backend().last_error().is_none());
    }

    #[test]
    fn a_finished_device_reports_the_end_once() {
        let fixture = Fixture::new();
        assert!(matches!(fixture.wait_for_event(), SelectionEvent::Emptied));
        fixture.compositor.finish_devices();
        assert!(matches!(
            fixture.wait_for_event(),
            SelectionEvent::Disconnected
        ));
        fixture.compositor.clear();
        drop(fixture.compositor);
        while fixture.context.iteration(false) {}
        assert!(fixture.events.borrow().is_empty());
    }
}
