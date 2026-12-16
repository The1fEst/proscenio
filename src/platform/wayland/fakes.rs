use gtk4::glib::IOCondition;
use std::collections::HashMap;
use std::ffi::CString;
use std::fs::File;
use std::io::{self, PipeReader, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;
use wayland_backend::protocol::{Argument, Interface, Message};
use wayland_backend::server::{
    Backend, ClientId, GlobalHandler, GlobalId, Handle, ObjectData, ObjectId,
};
use wayland_client::Connection;

use super::datacontrol::protocol::__interfaces::{
    EXT_DATA_CONTROL_MANAGER_V1_INTERFACE, EXT_DATA_CONTROL_OFFER_V1_INTERFACE,
};
use crate::platform::system::poll;

const SELECTION_OPCODE: u16 = 1;
const FINISHED_OPCODE: u16 = 2;
const PRIMARY_SELECTION_OPCODE: u16 = 3;
const DISPATCH_PERIOD: Duration = Duration::from_millis(10);

#[derive(Clone)]
pub enum FakeContent {
    Bytes(Vec<u8>),
    StalledBytes(Vec<u8>),
}

#[derive(Clone)]
enum Selection {
    Program(Vec<(String, FakeContent)>),
    Client { source: ObjectId },
}

#[derive(Default)]
struct ClipboardState {
    announcement_lock: Arc<Mutex<()>>,
    devices: Vec<(ClientId, ObjectId)>,
    source_mime_types: HashMap<ObjectId, Vec<String>>,
    selection: Option<Selection>,
    requested_mime_types: Vec<String>,
    stalled_destinations: Vec<OwnedFd>,
}

type SharedState = Arc<Mutex<ClipboardState>>;

fn lock(state: &SharedState) -> MutexGuard<'_, ClipboardState> {
    state.lock().unwrap()
}

fn send(handle: &Handle, sender_id: &ObjectId, opcode: u16, args: Vec<Argument<ObjectId, RawFd>>) {
    let _ = handle.send_event(Message {
        sender_id: sender_id.clone(),
        opcode,
        args: args.into_iter().collect(),
    });
}

fn to_string_argument(text: &str) -> Argument<ObjectId, RawFd> {
    Argument::Str(Some(Box::new(CString::new(text).unwrap())))
}

fn set_selection(handle: &Handle, state: &SharedState, selection: Option<Selection>) {
    let announcement_lock = lock(state).announcement_lock.clone();
    let _guard = announcement_lock.lock().unwrap();
    let (previous_selection, devices) = {
        let mut state = lock(state);
        let previous_selection = std::mem::replace(&mut state.selection, selection);
        (previous_selection, state.devices.clone())
    };
    if let Some(Selection::Client { source }) = previous_selection {
        send(handle, &source, 1, Vec::new());
    }
    for (client, device) in devices {
        announce_selection(handle, state, &client, &device);
    }
}

fn announce_selection(handle: &Handle, state: &SharedState, client: &ClientId, device: &ObjectId) {
    let selection = lock(state).selection.clone();
    announce(handle, state, (client, device), selection, SELECTION_OPCODE);
}

fn announce(
    handle: &Handle,
    state: &SharedState,
    (client, device): (&ClientId, &ObjectId),
    selection: Option<Selection>,
    opcode: u16,
) {
    let mime_types = {
        let state = lock(state);
        match &selection {
            None => Vec::new(),
            Some(Selection::Program(contents)) => {
                contents.iter().map(|(name, _)| name.clone()).collect()
            }
            Some(Selection::Client { source }) => state.source_mime_types[source].clone(),
        }
    };
    let Some(selection) = selection else {
        send(
            handle,
            device,
            opcode,
            vec![Argument::Object(ObjectId::null())],
        );
        return;
    };
    let data = Arc::new(OfferData {
        state: state.clone(),
        selection,
    });
    let Ok(offer) = handle.create_object::<()>(
        client.clone(),
        &EXT_DATA_CONTROL_OFFER_V1_INTERFACE,
        1,
        data,
    ) else {
        return;
    };
    send(handle, device, 0, vec![Argument::NewId(offer.clone())]);
    for name in mime_types {
        send(handle, &offer, 0, vec![to_string_argument(&name)]);
    }
    send(handle, device, opcode, vec![Argument::Object(offer)]);
}

struct OfferData {
    state: SharedState,
    selection: Selection,
}

impl ObjectData<()> for OfferData {
    fn request(
        self: Arc<Self>,
        handle: &Handle,
        _: &mut (),
        _: ClientId,
        message: Message<ObjectId, OwnedFd>,
    ) -> Option<Arc<dyn ObjectData<()>>> {
        let mut args = message.args.into_iter();
        if let (Some(Argument::Str(Some(name))), Some(Argument::Fd(destination))) =
            (args.next(), args.next())
        {
            let name = name.into_string().unwrap();
            lock(&self.state).requested_mime_types.push(name.clone());
            match &self.selection {
                Selection::Client { source } => {
                    let fd = Argument::Fd(destination.as_raw_fd());
                    send(handle, source, 0, vec![to_string_argument(&name), fd]);
                    let _ = handle.clone().flush(None);
                }
                Selection::Program(contents) => {
                    let content = contents
                        .iter()
                        .find(|(other_name, _)| *other_name == name)
                        .unwrap();
                    self.write(content.1.clone(), destination);
                }
            }
        }
        None
    }

    fn destroyed(self: Arc<Self>, _: &Handle, _: &mut (), _: ClientId, _: ObjectId) {}
}

impl OfferData {
    fn write(&self, content: FakeContent, destination: OwnedFd) {
        let mut file = File::from(destination);
        match content {
            FakeContent::Bytes(bytes) => {
                std::thread::spawn(move || {
                    let _ = file.write_all(&bytes);
                });
            }
            FakeContent::StalledBytes(bytes) => {
                let _ = file.write_all(&bytes);
                lock(&self.state).stalled_destinations.push(file.into());
            }
        }
    }
}

struct ObjectHandler {
    state: SharedState,
}

impl ObjectData<()> for ObjectHandler {
    fn request(
        self: Arc<Self>,
        handle: &Handle,
        _: &mut (),
        client: ClientId,
        message: Message<ObjectId, OwnedFd>,
    ) -> Option<Arc<dyn ObjectData<()>>> {
        let interface_name = message.sender_id.interface().name;
        let mut args = message.args.into_iter();
        match (interface_name, message.opcode, args.next()) {
            ("ext_data_control_manager_v1", 0, Some(Argument::NewId(source))) => {
                lock(&self.state)
                    .source_mime_types
                    .insert(source, Vec::new());
                Some(self)
            }
            ("ext_data_control_manager_v1", 1, Some(Argument::NewId(device))) => {
                let announcement_lock = lock(&self.state).announcement_lock.clone();
                let _guard = announcement_lock.lock().unwrap();
                lock(&self.state)
                    .devices
                    .push((client.clone(), device.clone()));
                announce_selection(handle, &self.state, &client, &device);
                Some(self)
            }
            ("ext_data_control_source_v1", 0, Some(Argument::Str(Some(name)))) => {
                let name = name.into_string().unwrap();
                if let Some(mime_types) = lock(&self.state)
                    .source_mime_types
                    .get_mut(&message.sender_id)
                {
                    mime_types.push(name);
                }
                None
            }
            ("ext_data_control_device_v1", 0, Some(Argument::Object(source))) => {
                let selection = (!source.is_null()).then_some(Selection::Client { source });
                set_selection(handle, &self.state, selection);
                None
            }
            _ => None,
        }
    }

    fn destroyed(self: Arc<Self>, handle: &Handle, _: &mut (), _: ClientId, object: ObjectId) {
        let is_selected = {
            let mut state = lock(&self.state);
            state.devices.retain(|(_, device)| *device != object);
            matches!(&state.selection, Some(Selection::Client { source }) if *source == object)
        };
        if is_selected {
            set_selection(handle, &self.state, None);
        }
    }
}

impl GlobalHandler<()> for ObjectHandler {
    fn bind(
        self: Arc<Self>,
        _: &Handle,
        _: &mut (),
        _: ClientId,
        _: GlobalId,
        _: ObjectId,
    ) -> Arc<dyn ObjectData<()>> {
        self
    }
}

pub struct FakeCompositor {
    state: SharedState,
    handle: Handle,
    is_stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeCompositor {
    pub fn new() -> Self {
        let mut backend: Backend<()> = Backend::new().unwrap();
        let handle = backend.handle();
        let state = SharedState::default();
        let interfaces: [&'static Interface; 2] = [
            &wayland_client::protocol::__interfaces::WL_SEAT_INTERFACE,
            &EXT_DATA_CONTROL_MANAGER_V1_INTERFACE,
        ];
        for interface in interfaces {
            let handler = Arc::new(ObjectHandler {
                state: state.clone(),
            });
            handle.create_global::<()>(interface, 1, handler);
        }
        let is_stopping = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let is_stopping = is_stopping.clone();
            move || {
                while !is_stopping.load(Ordering::Relaxed) {
                    let _ = backend.dispatch_all_clients(&mut ());
                    let _ = backend.flush(None);
                    let _ = poll::wait_until_ready(
                        [(backend.poll_fd(), IOCondition::IN)],
                        DISPATCH_PERIOD,
                    );
                }
            }
        });
        FakeCompositor {
            state,
            handle,
            is_stopping,
            thread: Some(thread),
        }
    }

    pub fn connect(&self) -> Connection {
        let (client_socket, server_socket) = UnixStream::pair().unwrap();
        self.handle
            .clone()
            .insert_client(server_socket, Arc::new(()))
            .unwrap();
        Connection::from_socket(client_socket).unwrap()
    }

    pub fn copy(&self, contents: &[(&str, FakeContent)]) {
        let contents = contents
            .iter()
            .map(|(name, content)| ((*name).to_owned(), content.clone()))
            .collect();
        self.set_selection(Some(Selection::Program(contents)));
    }

    pub fn select_primary(&self, mime_type: &str) {
        let content = FakeContent::Bytes(Vec::new());
        let selection = Selection::Program(vec![(mime_type.to_owned(), content)]);
        let devices = lock(&self.state).devices.clone();
        for (client, device) in devices {
            announce(
                &self.handle,
                &self.state,
                (&client, &device),
                Some(selection.clone()),
                PRIMARY_SELECTION_OPCODE,
            );
        }
        self.handle.clone().flush(None).unwrap();
    }

    pub fn finish_devices(&self) {
        for (_, device) in std::mem::take(&mut lock(&self.state).devices) {
            send(&self.handle, &device, FINISHED_OPCODE, Vec::new());
        }
        self.handle.clone().flush(None).unwrap();
    }

    pub fn clear(&self) {
        self.set_selection(None);
    }

    pub fn paste(&self, mime_type: &str) -> PipeReader {
        let (reader, writer) = io::pipe().unwrap();
        let Some(Selection::Client { source }) = lock(&self.state).selection.clone() else {
            panic!("no client offers the selection");
        };
        let args = vec![
            to_string_argument(mime_type),
            Argument::Fd(writer.as_raw_fd()),
        ];
        send(&self.handle, &source, 0, args);
        self.handle.clone().flush(None).unwrap();
        reader
    }

    pub fn client_mime_types(&self) -> Option<Vec<String>> {
        let state = lock(&self.state);
        match &state.selection {
            Some(Selection::Client { source }) => Some(state.source_mime_types[source].clone()),
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.state).selection.is_none()
    }

    pub fn requested_mime_types(&self) -> Vec<String> {
        lock(&self.state).requested_mime_types.clone()
    }

    fn set_selection(&self, selection: Option<Selection>) {
        set_selection(&self.handle, &self.state, selection);
        self.handle.clone().flush(None).unwrap();
    }
}

impl Drop for FakeCompositor {
    fn drop(&mut self) {
        self.is_stopping.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
