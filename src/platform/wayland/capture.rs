use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs::File;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::rc::Rc;
use std::time::{Duration, Instant};
use wayland_client::globals::GlobalListContents;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child, globals,
};

use crate::platform::wayland::gbm::{self, Gbm};
use crate::platform::wayland::readable;
use crate::platform::wayland::vulkan;

pub mod protocol {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/hyprland-toplevel-export-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/hyprland-toplevel-export-v1.xml");
}

pub mod dmabuf {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/linux-dmabuf-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/linux-dmabuf-v1.xml");
}

use dmabuf::zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1};
use dmabuf::zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1};
use dmabuf::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1;
use protocol::hyprland_toplevel_export_frame_v1::{self, HyprlandToplevelExportFrameV1};
use protocol::hyprland_toplevel_export_manager_v1::HyprlandToplevelExportManagerV1;

const FRAME: Duration = Duration::from_micros(1_000_000 / 30);
const REQUEST_RETENTION: Duration = Duration::from_secs(10);
const DMABUF_FAILURE_LIMIT: u32 = 2;
const RETRY_DELAY: Duration = Duration::from_secs(1);
pub const MAX_FAILURES: u32 = 3;

type DoneCallback = Box<dyn FnOnce(Option<gdk::Texture>)>;

struct Layout {
    format: gdk::MemoryFormat,
    code: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

impl Layout {
    fn pool_size(&self) -> Option<i32> {
        let (_, height) = signed_size(self.width, self.height)?;
        i32::try_from(self.stride)
            .ok()?
            .checked_mul(height)
            .filter(|size| *size > 0)
    }
}

fn signed_size(width: u32, height: u32) -> Option<(i32, i32)> {
    let positive = |side: u32| i32::try_from(side).ok().filter(|side| *side > 0);
    Some((positive(width)?, positive(height)?))
}

#[derive(Debug, PartialEq)]
enum Step {
    Wait,
    Release,
    Forget,
}

#[derive(Clone, Copy, Debug, Default)]
struct Progress {
    is_answered: bool,
    is_synced: bool,
    is_importing: bool,
    is_complete: bool,
    is_cancelled: bool,
}

fn choose_step(progress: Progress) -> Step {
    if progress.is_importing {
        return Step::Wait;
    }
    if !progress.is_answered {
        return if progress.is_synced {
            Step::Forget
        } else {
            Step::Wait
        };
    }
    if progress.is_complete || progress.is_cancelled {
        Step::Release
    } else {
        Step::Wait
    }
}

struct Pending {
    frame: HyprlandToplevelExportFrameV1,
    owner: u64,
    anchor: glib::WeakRef<gtk4::Widget>,
    window: u32,
    limit: (u32, u32),
    ignores_damage: bool,
    layout: Option<Layout>,
    offer: Option<(u32, u32, u32)>,
    file: Option<File>,
    pool: Option<WlShmPool>,
    params: Option<ZwpLinuxBufferParamsV1>,
    dmabuf: Option<gbm::Buffer>,
    buffer: Option<WlBuffer>,
    is_inverted: bool,
    is_answered: bool,
    is_synced: bool,
    is_success: Option<bool>,
    on_done: Option<DoneCallback>,
}

impl Pending {
    fn progress(&self) -> Progress {
        Progress {
            is_answered: self.is_answered,
            is_synced: self.is_synced,
            is_importing: self.params.is_some(),
            is_complete: self.is_success.is_some(),
            is_cancelled: self.on_done.is_none(),
        }
    }
}

struct State {
    shm: WlShm,
    linux_dmabuf: Option<ZwpLinuxDmabufV1>,
    main_device: Option<u64>,
    table: Vec<(u32, u64)>,
    accepted_modifiers: Vec<(u32, u64)>,
    gbm: Option<Gbm>,
    modifiers: Vec<(u32, u64)>,
    is_dmabuf_broken: bool,
    dmabuf_failures: HashMap<u32, u32>,
    pending: HashMap<u64, Pending>,
}

impl State {
    fn list_settled_ids(&self) -> Vec<u64> {
        self.pending
            .iter()
            .filter(|(_, pending)| choose_step(pending.progress()) != Step::Wait)
            .map(|(id, _)| *id)
            .collect()
    }

    fn cancel(&mut self, owner: u64) -> (Vec<Pending>, Vec<DoneCallback>) {
        let callbacks = self
            .pending
            .values_mut()
            .filter(|pending| pending.owner == owner)
            .filter_map(|pending| pending.on_done.take())
            .collect();
        let settled_requests = self
            .pending
            .extract_if(|_, pending| {
                pending.owner == owner && choose_step(pending.progress()) != Step::Wait
            })
            .map(|(_, pending)| pending)
            .collect();
        (settled_requests, callbacks)
    }
}

impl Dispatch<WlCallback, u64> for State {
    fn event(
        state: &mut State,
        _: &WlCallback,
        _: wl_callback::Event,
        id: &u64,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let Some(pending) = state.pending.get_mut(id) {
            pending.is_synced = true;
        }
    }
}

impl Dispatch<HyprlandToplevelExportFrameV1, u64> for State {
    fn event(
        state: &mut State,
        _: &HyprlandToplevelExportFrameV1,
        event: hyprland_toplevel_export_frame_v1::Event,
        id: &u64,
        _: &Connection,
        queue: &QueueHandle<State>,
    ) {
        let State {
            shm,
            linux_dmabuf,
            gbm,
            modifiers,
            is_dmabuf_broken,
            dmabuf_failures,
            pending,
            ..
        } = state;
        let Some(pending) = pending.get_mut(id) else {
            return;
        };
        pending.is_answered = true;
        if pending.on_done.is_none() {
            return;
        }
        match event {
            hyprland_toplevel_export_frame_v1::Event::Buffer {
                format: WEnum::Value(code),
                width,
                height,
                stride,
            } => {
                if pending.layout.is_none()
                    && let Some(format) = memory_format(code)
                {
                    pending.layout = Some(Layout {
                        format,
                        code,
                        width,
                        height,
                        stride,
                    });
                }
            }
            hyprland_toplevel_export_frame_v1::Event::LinuxDmabuf {
                format,
                width,
                height,
            } => {
                if pending.offer.is_none() {
                    pending.offer = Some((format, width, height));
                }
            }
            hyprland_toplevel_export_frame_v1::Event::BufferDone => {
                if let (Some((fourcc, width, height)), Some(linux_dmabuf), Some(gbm), false) = (
                    pending.offer,
                    linux_dmabuf.as_ref(),
                    gbm.as_ref(),
                    *is_dmabuf_broken,
                ) && let Some((signed_width, signed_height)) = signed_size(width, height)
                {
                    let format_modifiers: Vec<u64> = modifiers
                        .iter()
                        .filter(|(format, _)| *format == fourcc)
                        .map(|(_, modifier)| *modifier)
                        .collect();
                    if let Some(buffer) = gbm.allocate(width, height, fourcc, &format_modifiers) {
                        let params = linux_dmabuf.create_params(queue, *id);
                        for (index, plane) in buffer.planes.iter().enumerate() {
                            params.add(
                                plane.fd.as_fd(),
                                index as u32,
                                plane.offset,
                                plane.stride,
                                (buffer.modifier >> 32) as u32,
                                buffer.modifier as u32,
                            );
                        }
                        params.create(
                            signed_width,
                            signed_height,
                            fourcc,
                            zwp_linux_buffer_params_v1::Flags::empty(),
                        );
                        pending.params = Some(params);
                        pending.dmabuf = Some(buffer);
                        return;
                    }
                }
                copy_shm(shm, pending, *id, queue);
            }
            hyprland_toplevel_export_frame_v1::Event::Flags { flags } => {
                pending.is_inverted = match flags {
                    WEnum::Value(hyprland_toplevel_export_frame_v1::Flags::YInvert) => true,
                    WEnum::Unknown(bits) => bits & 1 == 1,
                };
            }
            hyprland_toplevel_export_frame_v1::Event::Ready { .. } => {
                if pending.dmabuf.is_some() {
                    dmabuf_failures.clear();
                }
                pending.is_success = Some(true);
            }
            hyprland_toplevel_export_frame_v1::Event::Failed => {
                if pending.dmabuf.is_some() && count_dmabuf_failure(dmabuf_failures, pending.window)
                {
                    *is_dmabuf_broken = true;
                }
                pending.is_success = Some(false);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpLinuxBufferParamsV1, u64> for State {
    fn event(
        state: &mut State,
        params: &ZwpLinuxBufferParamsV1,
        event: zwp_linux_buffer_params_v1::Event,
        id: &u64,
        _: &Connection,
        queue: &QueueHandle<State>,
    ) {
        params.destroy();
        let State {
            shm,
            is_dmabuf_broken,
            pending,
            ..
        } = state;
        let Some(pending) = pending.get_mut(id) else {
            return;
        };
        pending.params = None;
        let is_open = choose_step(pending.progress()) == Step::Wait;
        match event {
            zwp_linux_buffer_params_v1::Event::Created { buffer } => {
                if is_open {
                    pending.frame.copy(&buffer, pending.ignores_damage as i32);
                }
                pending.buffer = Some(buffer);
            }
            zwp_linux_buffer_params_v1::Event::Failed => {
                pending.dmabuf = None;
                if is_open {
                    *is_dmabuf_broken = true;
                    copy_shm(shm, pending, *id, queue);
                }
            }
        }
    }

    event_created_child!(State, ZwpLinuxBufferParamsV1, [
        zwp_linux_buffer_params_v1::EVT_CREATED_OPCODE => (WlBuffer, ()),
    ]);
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for State {
    fn event(
        state: &mut State,
        _: &ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            zwp_linux_dmabuf_feedback_v1::Event::MainDevice { device } => {
                if let Ok(bytes) = <[u8; 8]>::try_from(device.as_slice()) {
                    state.main_device = Some(u64::from_ne_bytes(bytes));
                }
            }
            zwp_linux_dmabuf_feedback_v1::Event::FormatTable { fd, size } => {
                let mut bytes = vec![0u8; size as usize];
                if File::from(fd).read_exact_at(&mut bytes, 0).is_ok() {
                    state.table = bytes
                        .as_chunks::<16>()
                        .0
                        .iter()
                        .map(|entry| {
                            (
                                u32::from_ne_bytes(entry[..4].try_into().unwrap()),
                                u64::from_ne_bytes(entry[8..].try_into().unwrap()),
                            )
                        })
                        .collect();
                }
            }
            zwp_linux_dmabuf_feedback_v1::Event::TrancheFormats { indices } => {
                for index in indices.as_chunks::<2>().0 {
                    let index = u16::from_ne_bytes([index[0], index[1]]) as usize;
                    if let Some(pair) = state.table.get(index)
                        && !state.accepted_modifiers.contains(pair)
                    {
                        state.accepted_modifiers.push(*pair);
                    }
                }
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ignore HyprlandToplevelExportManagerV1);
delegate_noop!(State: ignore ZwpLinuxDmabufV1);
delegate_noop!(State: ignore WlShm);
delegate_noop!(State: ignore WlShmPool);
delegate_noop!(State: ignore WlBuffer);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut State,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

thread_local! {
    static SHARED: RefCell<Option<Option<Rc<Shared>>>> = const { RefCell::new(None) };
    static REQUESTS: RefCell<HashMap<u32, Instant>> = RefCell::new(HashMap::new());
    static FIRST_TITLES: RefCell<HashMap<u32, Vec<String>>> = RefCell::new(HashMap::new());
}

pub fn list_requested_windows(period: Duration) -> Vec<u32> {
    REQUESTS.with_borrow(|requests| list_recent_windows(requests, Instant::now(), period))
}

pub fn list_first_titles() -> Vec<(u32, String)> {
    FIRST_TITLES.with_borrow(|titles| {
        titles
            .iter()
            .flat_map(|(window, titles)| titles.iter().map(|title| (*window, title.clone())))
            .collect()
    })
}

fn remember_title(titles: &mut HashMap<u32, Vec<String>>, window: u32, title: &str) {
    let window_titles = titles.entry(window).or_default();
    if !window_titles.iter().any(|entry| entry == title) {
        window_titles.push(title.to_owned());
    }
}

fn list_recent_windows(
    requests: &HashMap<u32, Instant>,
    now: Instant,
    period: Duration,
) -> Vec<u32> {
    requests
        .iter()
        .filter(|(_, moment)| now.saturating_duration_since(**moment) <= period)
        .map(|(window, _)| *window)
        .collect()
}

struct Shared {
    display: gdk::Display,
    connection: Connection,
    queue: RefCell<wayland_client::EventQueue<State>>,
    state: RefCell<State>,
    manager: HyprlandToplevelExportManagerV1,
    next_id: Cell<u64>,
    next_owner: Cell<u64>,
    is_pumping: Cell<bool>,
}

pub struct Capture {
    shared: Rc<Shared>,
    owner: u64,
    anchor: glib::WeakRef<gtk4::Widget>,
    request_slots: RefCell<HashMap<String, Instant>>,
    generation: Cell<u64>,
}

fn shared(display: &gdk::Display) -> Option<Rc<Shared>> {
    if let Some(shared) = SHARED.with_borrow(Clone::clone) {
        return shared;
    }
    let shared = Shared::new(display).map(Rc::new);
    SHARED.with_borrow_mut(|slot| *slot = Some(shared.clone()));
    shared
}

impl Shared {
    fn new(display: &gdk::Display) -> Option<Self> {
        let display = display.clone();
        let wayland = display
            .clone()
            .downcast::<gdk4_wayland::WaylandDisplay>()
            .ok()?;
        let native = wayland.wl_display_raw()?;
        let backend = unsafe {
            wayland_backend::sys::client::Backend::from_foreign_display(native.as_ptr().cast())
        };
        let connection = Connection::from_backend(backend);
        let (globals, mut queue) = globals::registry_queue_init::<State>(&connection).ok()?;
        let manager: HyprlandToplevelExportManagerV1 =
            globals.bind(&queue.handle(), 1..=1, ()).ok()?;
        let shm: WlShm = globals.bind(&queue.handle(), 1..=2, ()).ok()?;
        let linux_dmabuf: Option<ZwpLinuxDmabufV1> = globals.bind(&queue.handle(), 4..=5, ()).ok();
        let mut state = State {
            shm,
            main_device: None,
            table: Vec::new(),
            accepted_modifiers: Vec::new(),
            gbm: None,
            modifiers: Vec::new(),
            is_dmabuf_broken: false,
            dmabuf_failures: HashMap::new(),
            pending: HashMap::new(),
            linux_dmabuf,
        };
        if let Some(linux_dmabuf) = state.linux_dmabuf.as_ref() {
            let feedback = linux_dmabuf.get_default_feedback(&queue.handle(), ());
            let _ = queue.roundtrip(&mut state);
            feedback.destroy();
            state.table = Vec::new();
            let node = state.main_device.and_then(gbm::render_node);
            let sampled_modifiers = node
                .as_ref()
                .and_then(|node| std::fs::metadata(node).ok())
                .map(|metadata| vulkan::sampled_modifiers(gbm::numbers(metadata.rdev())))
                .unwrap_or_default();
            let formats = display.dmabuf_formats();
            state.modifiers = (0..formats.n_formats())
                .map(|index| formats.format(index))
                .filter(|pair| {
                    state.accepted_modifiers.contains(pair) && sampled_modifiers.contains(pair)
                })
                .collect();
            state.gbm = node
                .filter(|_| !state.modifiers.is_empty())
                .and_then(|node| Gbm::open(&node));
        }
        Some(Shared {
            display,
            connection,
            queue: RefCell::new(queue),
            state: RefCell::new(state),
            manager,
            next_id: Cell::new(0),
            next_owner: Cell::new(0),
            is_pumping: Cell::new(false),
        })
    }

    fn start_pump(self: &Rc<Self>) {
        if self.is_pumping.replace(true) {
            return;
        }
        let shared = self.clone();
        let fd = self.connection.backend().poll_fd().as_raw_fd();
        readable::add_watch(fd, move || {
            shared.pump();
            if shared.state.borrow().pending.is_empty() {
                shared.is_pumping.set(false);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    fn pump(&self) {
        {
            let mut queue = self.queue.borrow_mut();
            let mut state = self.state.borrow_mut();
            let _ = queue.dispatch_pending(&mut state);
            if let Some(guard) = queue.prepare_read() {
                let _ = guard.read();
            }
            let _ = queue.dispatch_pending(&mut state);
        }
        let _ = self.connection.flush();
        finish_requests(&self.connection, &self.state, |pending| {
            self.texture(pending)
        });
        let _ = self.connection.flush();
    }

    fn texture(&self, pending: &mut Pending) -> Option<gdk::Texture> {
        let Some(buffer) = pending.dmabuf.take() else {
            return shm_texture(pending);
        };
        let size = (buffer.width as usize, buffer.height as usize);
        let texture = match dmabuf_texture(&self.display, buffer) {
            Ok(texture) => texture,
            Err(error) => {
                eprintln!("capture: dmabuf import failed: {error}");
                self.state.borrow_mut().is_dmabuf_broken = true;
                return None;
            }
        };
        let Some(renderer) = pending
            .anchor
            .upgrade()
            .and_then(|anchor| anchor.native())
            .and_then(|native| native.renderer())
        else {
            return Some(texture);
        };
        let (width, height) = fit(size.0, size.1, pending.limit);
        let bounds = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
        let scale_node =
            gsk::TextureScaleNode::new(&texture, &bounds, gsk::ScalingFilter::Trilinear);
        let node: gsk::RenderNode = if pending.is_inverted {
            let flip = gsk::Transform::new()
                .translate(&graphene::Point::new(0.0, height as f32))
                .scale(1.0, -1.0);
            gsk::TransformNode::new(scale_node, Some(&flip)).upcast()
        } else {
            scale_node.upcast()
        };
        Some(renderer.render_texture(&node, Some(&bounds)))
    }
}

impl Capture {
    pub fn new(anchor: &impl IsA<gtk4::Widget>) -> Option<Rc<Self>> {
        let shared = shared(&anchor.display())?;
        let owner = shared.next_owner.get();
        shared.next_owner.set(owner + 1);
        {
            let mut state = shared.state.borrow_mut();
            state.is_dmabuf_broken = false;
            state.dmabuf_failures.clear();
        }
        Some(Rc::new(Capture {
            shared,
            owner,
            anchor: anchor.upcast_ref::<gtk4::Widget>().downgrade(),
            request_slots: RefCell::new(HashMap::new()),
            generation: Cell::new(0),
        }))
    }

    pub fn grab(
        self: &Rc<Self>,
        address: &str,
        title: &str,
        limit: (u32, u32),
        on_done: impl FnOnce(Option<gdk::Texture>) + 'static,
    ) {
        self.request(address, title, limit, true, on_done);
    }

    pub fn next_frame(
        self: &Rc<Self>,
        address: &str,
        title: &str,
        limit: (u32, u32),
        on_done: impl FnOnce(Option<gdk::Texture>) + 'static,
    ) {
        self.request(address, title, limit, false, on_done);
    }

    pub fn stop(&self) {
        cancel_requests(&self.shared.connection, &self.shared.state, self.owner);
        self.request_slots.borrow_mut().clear();
        self.generation.set(self.generation.get() + 1);
        let _ = self.shared.connection.flush();
    }

    fn request(
        self: &Rc<Self>,
        address: &str,
        title: &str,
        limit: (u32, u32),
        ignores_damage: bool,
        on_done: impl FnOnce(Option<gdk::Texture>) + 'static,
    ) {
        let Ok(handle) = u64::from_str_radix(address.trim_start_matches("0x"), 16) else {
            on_done(None);
            return;
        };
        let window = handle as u32;
        let now = Instant::now();
        let previous_slot = self.request_slots.borrow().get(address).copied();
        let delay = calculate_delay(previous_slot, now, FRAME);
        if !delay.is_zero() {
            let capture = self.clone();
            let address = address.to_owned();
            let title = title.to_owned();
            let generation = self.generation.get();
            let delay_millis = delay.as_nanos().div_ceil(1_000_000) as u64;
            glib::timeout_add_local_once(Duration::from_millis(delay_millis), move || {
                if capture.generation.get() == generation {
                    capture.request(&address, &title, limit, ignores_damage, on_done);
                }
            });
            return;
        }
        self.request_slots.borrow_mut().insert(
            address.to_owned(),
            calculate_next_slot(previous_slot, now, FRAME),
        );
        let is_first_request = REQUESTS.with_borrow_mut(|requests| {
            requests
                .retain(|_, moment| now.saturating_duration_since(*moment) <= REQUEST_RETENTION);
            requests.insert(window, now).is_none()
        });
        if is_first_request {
            FIRST_TITLES.with_borrow_mut(|titles| remember_title(titles, window, title));
        }
        let shared = &self.shared;
        let id = shared.next_id.get();
        shared.next_id.set(id + 1);
        let frame = {
            let queue = shared.queue.borrow();
            request_frame(
                &shared.connection,
                &shared.manager,
                &queue.handle(),
                window,
                id,
            )
        };
        shared.state.borrow_mut().pending.insert(
            id,
            Pending {
                frame,
                owner: self.owner,
                anchor: self.anchor.clone(),
                window,
                limit,
                ignores_damage,
                layout: None,
                offer: None,
                file: None,
                pool: None,
                params: None,
                dmabuf: None,
                buffer: None,
                is_inverted: false,
                is_answered: false,
                is_synced: false,
                is_success: None,
                on_done: Some(Box::new(on_done)),
            },
        );
        let _ = shared.connection.flush();
        shared.start_pump();
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop();
    }
}

fn request_frame(
    connection: &Connection,
    manager: &HyprlandToplevelExportManagerV1,
    queue: &QueueHandle<State>,
    window: u32,
    id: u64,
) -> HyprlandToplevelExportFrameV1 {
    let frame = manager.capture_toplevel(0, window, queue, id);
    connection.display().sync(queue, id);
    frame
}

fn finish_requests(
    connection: &Connection,
    state: &RefCell<State>,
    build_texture: impl Fn(&mut Pending) -> Option<gdk::Texture>,
) {
    let settled_ids = state.borrow().list_settled_ids();
    for id in settled_ids {
        let Some(mut pending) = state.borrow_mut().pending.remove(&id) else {
            continue;
        };
        let texture = if pending.is_success == Some(true) {
            build_texture(&mut pending)
        } else {
            None
        };
        release(connection, &mut pending);
        if let Some(on_done) = pending.on_done.take() {
            on_done(texture);
        }
    }
}

fn cancel_requests(connection: &Connection, state: &RefCell<State>, owner: u64) {
    let (mut settled_requests, callbacks) = state.borrow_mut().cancel(owner);
    for pending in &mut settled_requests {
        release(connection, pending);
    }
    drop(callbacks);
}

pub fn choose_retry_delay(failure_count: u32) -> Duration {
    if failure_count >= MAX_FAILURES {
        RETRY_DELAY
    } else {
        Duration::ZERO
    }
}

fn calculate_delay(previous_slot: Option<Instant>, now: Instant, interval: Duration) -> Duration {
    previous_slot.map_or(Duration::ZERO, |slot| {
        (slot + interval).saturating_duration_since(now)
    })
}

fn calculate_next_slot(
    previous_slot: Option<Instant>,
    now: Instant,
    interval: Duration,
) -> Instant {
    match previous_slot {
        Some(slot) if now.saturating_duration_since(slot + interval) < interval => slot + interval,
        _ => now,
    }
}

fn count_dmabuf_failure(failures: &mut HashMap<u32, u32>, window: u32) -> bool {
    let count = failures.entry(window).or_default();
    *count += 1;
    *count >= DMABUF_FAILURE_LIMIT
}

fn copy_shm(shm: &WlShm, pending: &mut Pending, id: u64, queue: &QueueHandle<State>) {
    let Some((layout, size)) = pending
        .layout
        .as_ref()
        .and_then(|layout| Some((layout, layout.pool_size()?)))
    else {
        pending.is_success = Some(false);
        return;
    };
    let Some(file) = scratch_file(id, size as u64) else {
        pending.is_success = Some(false);
        return;
    };
    let pool = shm.create_pool(file.as_fd(), size, queue, ());
    let buffer = pool.create_buffer(
        0,
        layout.width as i32,
        layout.height as i32,
        layout.stride as i32,
        layout.code,
        queue,
        (),
    );
    pending.frame.copy(&buffer, pending.ignores_damage as i32);
    pending.file = Some(file);
    pending.pool = Some(pool);
    pending.buffer = Some(buffer);
}

fn release(connection: &Connection, pending: &mut Pending) {
    if choose_step(pending.progress()) == Step::Forget {
        // Before hyprwm/Hyprland@f60ccba948 a missing window gets no frame, and a destroy request
        // for an object the compositor does not know is a fatal protocol error.
        let _ = connection.backend().destroy_object(&pending.frame.id());
        return;
    }
    pending.frame.destroy();
    if let Some(buffer) = pending.buffer.take() {
        buffer.destroy();
    }
    if let Some(pool) = pending.pool.take() {
        pool.destroy();
    }
}

fn memory_format(code: wl_shm::Format) -> Option<gdk::MemoryFormat> {
    match code {
        wl_shm::Format::Argb8888 => Some(gdk::MemoryFormat::B8g8r8a8Premultiplied),
        wl_shm::Format::Xrgb8888 => Some(gdk::MemoryFormat::B8g8r8x8),
        wl_shm::Format::Abgr8888 => Some(gdk::MemoryFormat::R8g8b8a8Premultiplied),
        wl_shm::Format::Xbgr8888 => Some(gdk::MemoryFormat::R8g8b8x8),
        _ => None,
    }
}

fn scratch_file(id: u64, size: u64) -> Option<File> {
    let path =
        glib::user_runtime_dir().join(format!("proscenio-capture-{}-{id}", std::process::id()));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .ok()?;
    let _ = std::fs::remove_file(&path);
    file.set_len(size).ok()?;
    Some(file)
}

fn dmabuf_texture(
    display: &gdk::Display,
    buffer: gbm::Buffer,
) -> Result<gdk::Texture, glib::Error> {
    let mut builder = gdk::DmabufTextureBuilder::new()
        .set_display(display)
        .set_width(buffer.width)
        .set_height(buffer.height)
        .set_fourcc(buffer.fourcc)
        .set_modifier(buffer.modifier)
        .set_n_planes(buffer.planes.len() as u32);
    for (index, plane) in buffer.planes.iter().enumerate() {
        let index = index as u32;
        builder = unsafe { builder.set_fd(index, plane.fd.as_raw_fd()) }
            .set_stride(index, plane.stride)
            .set_offset(index, plane.offset);
    }
    unsafe { builder.build_with_release_func(move || drop(buffer)) }
}

fn shm_texture(pending: &Pending) -> Option<gdk::Texture> {
    let layout = pending.layout.as_ref()?;
    let file = pending.file.as_ref()?;
    let stride = layout.stride as usize;
    let size = (layout.width as usize, layout.height as usize);
    let mut bytes = vec![0u8; stride * size.1];
    file.read_exact_at(&mut bytes, 0).ok()?;
    Some(shrink_texture(
        &bytes,
        stride,
        size,
        layout.format,
        pending.limit,
        pending.is_inverted,
    ))
}

fn shrink_texture(
    bytes: &[u8],
    stride: usize,
    (width, height): (usize, usize),
    format: gdk::MemoryFormat,
    limit: (u32, u32),
    is_inverted: bool,
) -> gdk::Texture {
    let (target_width, target_height) = fit(width, height, limit);
    let pixels = shrink(
        bytes,
        stride,
        (width, height),
        (target_width, target_height),
        is_inverted,
    );
    gdk::MemoryTexture::new(
        target_width as i32,
        target_height as i32,
        format,
        &glib::Bytes::from_owned(pixels),
        target_width * 4,
    )
    .upcast()
}

fn fit(width: usize, height: usize, (max_width, max_height): (u32, u32)) -> (usize, usize) {
    let scale = (max_width as f64 / width as f64)
        .min(max_height as f64 / height as f64)
        .min(1.0);
    (
        ((width as f64 * scale).round() as usize).max(1),
        ((height as f64 * scale).round() as usize).max(1),
    )
}

fn shrink(
    bytes: &[u8],
    stride: usize,
    (width, height): (usize, usize),
    (target_width, target_height): (usize, usize),
    is_inverted: bool,
) -> Vec<u8> {
    let mut out = vec![0u8; target_width * target_height * 4];
    for target_y in 0..target_height {
        let top = target_y * height / target_height;
        let bottom = ((target_y + 1) * height / target_height).max(top + 1);
        for target_x in 0..target_width {
            let left = target_x * width / target_width;
            let right = ((target_x + 1) * width / target_width).max(left + 1);
            let mut sum = [0u32; 4];
            for y in top..bottom {
                let row = if is_inverted { height - 1 - y } else { y };
                let pixels = &bytes[row * stride + left * 4..row * stride + right * 4];
                for pixel in pixels.as_chunks::<4>().0 {
                    for (total, channel) in sum.iter_mut().zip(pixel) {
                        *total += *channel as u32;
                    }
                }
            }
            let count = ((bottom - top) * (right - left)) as u32;
            let at = (target_y * target_width + target_x) * 4;
            for (slot, total) in out[at..at + 4].iter_mut().zip(sum) {
                *slot = ((total + count / 2) / count) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use wayland_client::EventQueue;

    const COPY_OPCODE: u32 = 0;
    const DESTROY_FRAME_OPCODE: u32 = 1;
    const DESTROY_BUFFER_OPCODE: u32 = 0;
    const FIRST_SERVER_ID: u32 = 0xff00_0000;

    #[test]
    fn a_window_with_a_negative_size_gets_no_capture_buffer() {
        let layout = |width: i32, height: i32, stride: i32| Layout {
            format: gdk::MemoryFormat::B8g8r8x8,
            code: wl_shm::Format::Xrgb8888,
            width: width as u32,
            height: height as u32,
            stride: stride as u32,
        };
        assert_eq!(layout(1268, 1386, 5072).pool_size(), Some(5072 * 1386));
        assert_eq!(layout(-10, -8, -40).pool_size(), None);
        assert_eq!(layout(0, 0, 0).pool_size(), None);
        assert_eq!(layout(40_000, 40_000, 160_000).pool_size(), None);
        assert_eq!(signed_size(1268, 1386), Some((1268, 1386)));
        assert_eq!(signed_size(-10i32 as u32, -8i32 as u32), None);
        assert_eq!(signed_size(0, 1386), None);
    }

    #[test]
    fn dmabuf_is_given_up_only_after_the_same_window_fails_twice() {
        let mut failures = HashMap::new();
        assert!(!count_dmabuf_failure(&mut failures, 1));
        assert!(!count_dmabuf_failure(&mut failures, 2));
        assert!(count_dmabuf_failure(&mut failures, 1));
    }

    #[test]
    fn requests_follow_the_interval_without_drifting_when_a_timer_fires_late() {
        let start = Instant::now();
        let interval = Duration::from_millis(33);
        let lateness = Duration::from_millis(2);
        assert_eq!(calculate_delay(None, start, interval), Duration::ZERO);
        assert_eq!(
            calculate_delay(Some(start), start + Duration::from_millis(10), interval),
            Duration::from_millis(23)
        );
        assert_eq!(
            calculate_delay(Some(start), start + interval + lateness, interval),
            Duration::ZERO
        );
        let mut slot = start;
        for step in 1..=10u32 {
            slot = calculate_next_slot(Some(slot), start + interval * step + lateness, interval);
        }
        assert_eq!(slot, start + interval * 10);
    }

    #[test]
    fn a_window_is_retried_slowly_after_three_failures() {
        for (failure_count, delay) in [
            (0, Duration::ZERO),
            (2, Duration::ZERO),
            (3, Duration::from_secs(1)),
            (4, Duration::from_secs(1)),
        ] {
            assert_eq!(choose_retry_delay(failure_count), delay, "{failure_count}");
        }
    }

    #[test]
    fn a_request_that_comes_much_too_late_starts_a_new_cadence() {
        let start = Instant::now();
        let interval = Duration::from_millis(33);
        let now = start + interval * 3;
        assert_eq!(calculate_next_slot(Some(start), now, interval), now);
        assert_eq!(calculate_next_slot(None, now, interval), now);
    }

    struct FakeCompositor {
        socket: UnixStream,
    }

    impl FakeCompositor {
        fn send(&mut self, object: u32, opcode: u32, arguments: &[u32]) {
            let size = 8 + 4 * arguments.len() as u32;
            let bytes: Vec<u8> = [object, size << 16 | opcode]
                .iter()
                .chain(arguments)
                .flat_map(|word| word.to_ne_bytes())
                .collect();
            self.socket.write_all(&bytes).unwrap();
        }

        fn send_global(&mut self, name: u32, interface: &str, version: u32) {
            let mut text = interface.as_bytes().to_vec();
            text.push(0);
            let length = text.len() as u32;
            text.resize(text.len().next_multiple_of(4), 0);
            let mut arguments = vec![name, length];
            arguments.extend(
                text.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|chunk| u32::from_ne_bytes(*chunk)),
            );
            arguments.push(version);
            self.send(2, 0, &arguments);
        }

        fn read_requests(&mut self) -> Vec<(u32, u32)> {
            let mut bytes = Vec::new();
            let error = self.socket.read_to_end(&mut bytes).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
            let words: Vec<u32> = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|chunk| u32::from_ne_bytes(*chunk))
                .collect();
            let mut requests = Vec::new();
            let mut remaining_words = words.as_slice();
            while let [sender, header, ..] = remaining_words {
                requests.push((*sender, header & 0xffff));
                remaining_words = &remaining_words[(header >> 16) as usize / 4..];
            }
            requests
        }

        fn read_opcodes(&mut self, object: u32) -> Vec<u32> {
            self.read_requests()
                .iter()
                .filter(|(sender, _)| *sender == object)
                .map(|(_, opcode)| *opcode)
                .collect()
        }
    }

    struct Client {
        connection: Connection,
        queue: EventQueue<State>,
        state: RefCell<State>,
        manager: HyprlandToplevelExportManagerV1,
        finished_ids: Rc<RefCell<Vec<u64>>>,
    }

    impl Client {
        fn connect() -> (Self, FakeCompositor) {
            let (client, server) = UnixStream::pair().unwrap();
            server.set_nonblocking(true).unwrap();
            let mut compositor = FakeCompositor { socket: server };
            compositor.send_global(1, "hyprland_toplevel_export_manager_v1", 1);
            compositor.send_global(2, "wl_shm", 1);
            compositor.send_global(3, "zwp_linux_dmabuf_v1", 4);
            compositor.send(3, 0, &[0]);
            let connection = Connection::from_socket(client).unwrap();
            let (globals, queue) = globals::registry_queue_init::<State>(&connection).unwrap();
            let handle = queue.handle();
            let state = State {
                shm: globals.bind(&handle, 1..=1, ()).unwrap(),
                linux_dmabuf: Some(globals.bind(&handle, 4..=4, ()).unwrap()),
                main_device: None,
                table: Vec::new(),
                accepted_modifiers: Vec::new(),
                gbm: None,
                modifiers: Vec::new(),
                is_dmabuf_broken: false,
                dmabuf_failures: HashMap::new(),
                pending: HashMap::new(),
            };
            let client = Client {
                manager: globals.bind(&handle, 1..=1, ()).unwrap(),
                connection,
                queue,
                state: RefCell::new(state),
                finished_ids: Rc::default(),
            };
            (client, compositor)
        }

        fn request(&mut self, id: u64, owner: u64) -> u32 {
            let frame = request_frame(
                &self.connection,
                &self.manager,
                &self.queue.handle(),
                id as u32,
                id,
            );
            let frame_id = frame.id().protocol_id();
            let finished_ids = self.finished_ids.clone();
            self.state.get_mut().pending.insert(
                id,
                Pending {
                    frame,
                    owner,
                    anchor: glib::WeakRef::new(),
                    window: id as u32,
                    limit: (1, 1),
                    ignores_damage: true,
                    layout: None,
                    offer: None,
                    file: None,
                    pool: None,
                    params: None,
                    dmabuf: None,
                    buffer: None,
                    is_inverted: false,
                    is_answered: false,
                    is_synced: false,
                    is_success: None,
                    on_done: Some(Box::new(move |_| finished_ids.borrow_mut().push(id))),
                },
            );
            frame_id
        }

        fn create_params(&mut self, id: u64) -> u32 {
            let state = self.state.get_mut();
            let linux_dmabuf = state.linux_dmabuf.as_ref().unwrap();
            let params = linux_dmabuf.create_params(&self.queue.handle(), id);
            params.create(1, 1, 0, zwp_linux_buffer_params_v1::Flags::empty());
            let params_id = params.id().protocol_id();
            state.pending.get_mut(&id).unwrap().params = Some(params);
            params_id
        }

        fn dispatch(&mut self) {
            assert_eq!(
                readable::pump(&self.connection, &mut self.queue, self.state.get_mut()),
                glib::ControlFlow::Continue
            );
            finish_requests(&self.connection, &self.state, |_| None);
            self.connection.flush().unwrap();
        }

        fn stop(&self, owner: u64) {
            cancel_requests(&self.connection, &self.state, owner);
            self.connection.flush().unwrap();
        }

        fn list_pending_ids(&self) -> Vec<u64> {
            let mut ids: Vec<u64> = self.state.borrow().pending.keys().copied().collect();
            ids.sort();
            ids
        }
    }

    #[test]
    fn a_request_is_closed_only_once_its_objects_are_known() {
        let open_progress = Progress::default();
        let answered_progress = Progress {
            is_answered: true,
            ..open_progress
        };
        let importing_progress = Progress {
            is_importing: true,
            ..answered_progress
        };
        for (progress, step) in [
            (open_progress, Step::Wait),
            (answered_progress, Step::Wait),
            (importing_progress, Step::Wait),
            (
                Progress {
                    is_synced: true,
                    ..open_progress
                },
                Step::Forget,
            ),
            (
                Progress {
                    is_synced: true,
                    ..answered_progress
                },
                Step::Wait,
            ),
            (
                Progress {
                    is_complete: true,
                    ..answered_progress
                },
                Step::Release,
            ),
            (
                Progress {
                    is_complete: true,
                    ..importing_progress
                },
                Step::Wait,
            ),
            (
                Progress {
                    is_cancelled: true,
                    ..open_progress
                },
                Step::Wait,
            ),
            (
                Progress {
                    is_cancelled: true,
                    is_synced: true,
                    ..open_progress
                },
                Step::Forget,
            ),
            (
                Progress {
                    is_cancelled: true,
                    ..answered_progress
                },
                Step::Release,
            ),
            (
                Progress {
                    is_cancelled: true,
                    ..importing_progress
                },
                Step::Wait,
            ),
        ] {
            assert_eq!(choose_step(progress), step, "{progress:?}");
        }
    }

    #[test]
    fn a_missing_window_fails_without_a_request_for_its_frame() {
        for (is_stopped, finished_ids) in [(false, &[7][..]), (true, &[])] {
            let (mut client, mut compositor) = Client::connect();
            let frame = client.request(7, 0);
            if is_stopped {
                client.stop(0);
            }
            client.dispatch();
            assert_eq!(client.list_pending_ids(), [7]);
            compositor.send(frame + 1, 0, &[0]);
            client.dispatch();
            assert!(client.list_pending_ids().is_empty());
            assert_eq!(*client.finished_ids.borrow(), finished_ids);
            assert!(compositor.read_opcodes(frame).is_empty());
        }
    }

    #[test]
    fn a_stopped_request_is_released_once_answered_and_others_go_on() {
        let (mut client, mut compositor) = Client::connect();
        let stopped_frame = client.request(1, 0);
        let other_frame = client.request(2, 1);
        client.stop(0);
        assert_eq!(client.list_pending_ids(), [1, 2]);
        for frame in [stopped_frame, other_frame] {
            compositor.send(frame, 0, &[1, 4, 4, 16]);
        }
        compositor.send(stopped_frame, 6, &[]);
        client.dispatch();
        assert_eq!(client.list_pending_ids(), [2]);
        assert_eq!(
            compositor.read_opcodes(stopped_frame),
            [DESTROY_FRAME_OPCODE]
        );
        compositor.send(other_frame, 4, &[]);
        client.dispatch();
        assert!(client.list_pending_ids().is_empty());
        assert_eq!(compositor.read_opcodes(other_frame), [DESTROY_FRAME_OPCODE]);
        assert_eq!(*client.finished_ids.borrow(), [2]);
    }

    #[test]
    fn stopping_releases_an_answered_request_at_once() {
        let (mut client, mut compositor) = Client::connect();
        let frame = client.request(1, 0);
        compositor.send(frame, 0, &[1, 4, 4, 16]);
        client.dispatch();
        client.stop(0);
        assert!(client.list_pending_ids().is_empty());
        assert_eq!(compositor.read_opcodes(frame), [DESTROY_FRAME_OPCODE]);
        assert!(client.finished_ids.borrow().is_empty());
    }

    #[test]
    fn stopping_during_an_import_keeps_the_server_ids_in_step() {
        let (mut client, mut compositor) = Client::connect();
        let stopped_frame = client.request(1, 0);
        let other_frame = client.request(2, 1);
        for frame in [stopped_frame, other_frame] {
            compositor.send(frame, 0, &[1, 4, 4, 16]);
        }
        client.dispatch();
        let stopped_params = client.create_params(1);
        let other_params = client.create_params(2);
        client.stop(0);
        assert_eq!(client.list_pending_ids(), [1, 2]);
        compositor.send(stopped_params, 0, &[FIRST_SERVER_ID]);
        compositor.send(other_params, 0, &[FIRST_SERVER_ID + 1]);
        client.dispatch();
        assert_eq!(client.list_pending_ids(), [2]);
        let requests = compositor.read_requests();
        for (request, is_sent) in [
            ((stopped_frame, COPY_OPCODE), false),
            ((stopped_frame, DESTROY_FRAME_OPCODE), true),
            ((FIRST_SERVER_ID, DESTROY_BUFFER_OPCODE), true),
            ((other_frame, COPY_OPCODE), true),
            ((other_frame, DESTROY_FRAME_OPCODE), false),
        ] {
            assert_eq!(requests.contains(&request), is_sent, "{request:?}");
        }
    }

    #[test]
    fn a_rejected_import_of_a_stopped_request_changes_nothing_for_others() {
        let (mut client, mut compositor) = Client::connect();
        let frame = client.request(1, 0);
        compositor.send(frame, 0, &[1, 4, 4, 16]);
        client.dispatch();
        let params = client.create_params(1);
        client.stop(0);
        compositor.send(params, 1, &[]);
        client.dispatch();
        assert!(client.list_pending_ids().is_empty());
        assert!(!client.state.borrow().is_dmabuf_broken);
        assert_eq!(compositor.read_opcodes(frame), [DESTROY_FRAME_OPCODE]);
    }

    #[test]
    fn a_window_keeps_each_distinct_title_it_was_first_requested_with() {
        let mut titles = HashMap::new();
        remember_title(&mut titles, 1, "Old");
        remember_title(&mut titles, 1, "Old");
        remember_title(&mut titles, 1, "New");
        remember_title(&mut titles, 2, "Other");
        assert_eq!(titles[&1], ["Old", "New"]);
        assert_eq!(titles[&2], ["Other"]);
    }

    #[test]
    fn a_request_counts_only_for_the_period_after_it() {
        let now = Instant::now();
        let period = Duration::from_secs(2);
        let requests = HashMap::from([
            (1, now),
            (2, now - period),
            (3, now - period - Duration::from_millis(1)),
        ]);
        let mut windows = list_recent_windows(&requests, now, period);
        windows.sort();
        assert_eq!(windows, [1, 2]);
        assert!(list_recent_windows(&HashMap::new(), now, period).is_empty());
    }
}
