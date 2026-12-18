use gtk4::gio;
use gtk4::glib::Variant;
use gtk4::prelude::*;
use std::collections::HashMap;
use std::io;
use std::rc::Rc;

use super::keysource::{Key, KeyLookup, KeySource};
use super::pam;

const NAME: &str = "org.freedesktop.secrets";
const PATH: &str = "/org/freedesktop/secrets";
const SERVICE: &str = "org.freedesktop.Secret.Service";
const COLLECTION: &str = "org.freedesktop.Secret.Collection";
const ITEM: &str = "org.freedesktop.Secret.Item";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const BUS_NAME: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const NO_OBJECT: &str = "/";
const TIMEOUT_MILLIS: i32 = 10_000;
const KEY_LABEL: &str = "proscenio file encryption key";
const KEY_ATTRIBUTES: [(&str, &str); 2] =
    [("application", "proscenio"), ("purpose", "file-encryption")];

pub struct SecretService {
    bus: Option<gio::DBusConnection>,
}

impl SecretService {
    pub fn new(bus: Option<gio::DBusConnection>) -> Self {
        SecretService { bus }
    }

    fn call(
        &self,
        (name, path): (&str, &str),
        interface: &str,
        method: &str,
        arguments: &Variant,
    ) -> Option<Variant> {
        self.bus
            .as_ref()?
            .call_sync(
                Some(name),
                path,
                interface,
                method,
                Some(arguments),
                None,
                gio::DBusCallFlags::NONE,
                TIMEOUT_MILLIS,
                gio::Cancellable::NONE,
            )
            .ok()
    }

    fn call_bus(&self, method: &str, arguments: &Variant) -> Option<Variant> {
        self.call((BUS_NAME, BUS_PATH), BUS_NAME, method, arguments)
    }

    fn call_service(&self, method: &str, arguments: &Variant) -> Option<Variant> {
        self.call((NAME, PATH), SERVICE, method, arguments)
    }

    fn read_property(&self, path: &str, interface: &str, property: &str) -> Option<Variant> {
        self.call(
            (NAME, path),
            PROPERTIES,
            "Get",
            &(interface, property).to_variant(),
        )?
        .child_value(0)
        .as_variant()
    }

    fn is_locked(&self, collection: &str) -> Option<bool> {
        self.read_property(collection, COLLECTION, "Locked")?.get()
    }

    fn read_default_collection(&self) -> Option<String> {
        let reply = self.call_service("ReadAlias", &("default",).to_variant())?;
        let collection = reply.child_value(0).str()?.to_owned();
        (collection != NO_OBJECT).then_some(collection)
    }

    fn with_session<T>(&self, action: impl FnOnce(&Variant) -> Option<T>) -> Option<T> {
        let session = self
            .call_service("OpenSession", &("plain", "".to_variant()).to_variant())?
            .child_value(1);
        let result = action(&session);
        self.call(
            (NAME, session.str()?),
            "org.freedesktop.Secret.Session",
            "Close",
            &().to_variant(),
        );
        result
    }

    fn try_look_up(&self) -> Option<KeyLookup> {
        let mut has_locked_collection = false;
        let mut items = Vec::new();
        for collection in read_paths(&self.read_property(PATH, SERVICE, "Collections")?) {
            if self.is_locked(&collection)? {
                has_locked_collection = true;
                continue;
            }
            let reply = self.call(
                (NAME, &collection),
                COLLECTION,
                "SearchItems",
                &(HashMap::from(KEY_ATTRIBUTES),).to_variant(),
            )?;
            items.extend(read_paths(&reply.child_value(0)));
        }
        if items.is_empty() && self.is_locked(&self.read_default_collection()?)? {
            return None;
        }
        Some(KeyLookup::Unlocked {
            keys: self.read_keys(&items)?,
            has_locked_collection,
        })
    }

    fn read_keys(&self, items: &[String]) -> Option<Vec<Key>> {
        let mut dated_keys = Vec::new();
        for item in items {
            let created_secs: u64 = self.read_property(item, ITEM, "Created")?.get()?;
            let key = self.with_session(|session| {
                let reply = self.call(
                    (NAME, item),
                    ITEM,
                    "GetSecret",
                    &Variant::tuple_from_iter([session.clone()]),
                )?;
                let mut secret: Vec<u8> = reply.child_value(0).child_value(2).get()?;
                let key = Key::from_secret(&secret);
                pam::wipe(&mut secret);
                Some(key)
            })?;
            dated_keys.extend(key.map(|key| (created_secs, item, key)));
        }
        if dated_keys.is_empty() && !items.is_empty() {
            return None;
        }
        dated_keys.sort_by(|first_key, second_key| {
            (first_key.0, first_key.1).cmp(&(second_key.0, second_key.1))
        });
        Some(dated_keys.into_iter().map(|(_, _, key)| key).collect())
    }

    fn try_store(&self, key: &Key) -> Option<()> {
        let collection = self.read_default_collection()?;
        let properties: HashMap<String, Variant> = HashMap::from([
            (format!("{ITEM}.Label"), KEY_LABEL.to_variant()),
            (
                format!("{ITEM}.Attributes"),
                HashMap::from(KEY_ATTRIBUTES).to_variant(),
            ),
        ]);
        let prompt = self
            .with_session(|session| {
                let secret = Variant::tuple_from_iter([
                    session.clone(),
                    Variant::array_from_fixed_array::<u8>(&[]),
                    Variant::array_from_fixed_array(key.as_bytes()),
                    "application/octet-stream".to_variant(),
                ]);
                self.call(
                    (NAME, &collection),
                    COLLECTION,
                    "CreateItem",
                    &Variant::tuple_from_iter([
                        properties.to_variant(),
                        secret,
                        false.to_variant(),
                    ]),
                )
            })?
            .child_value(1);
        let prompt = prompt.str()?;
        if prompt == NO_OBJECT {
            return Some(());
        }
        self.call(
            (NAME, prompt),
            "org.freedesktop.Secret.Prompt",
            "Dismiss",
            &().to_variant(),
        );
        None
    }
}

impl SecretService {
    pub fn has_owner(&self) -> Option<bool> {
        self.call_bus("NameHasOwner", &(NAME,).to_variant())?
            .child_value(0)
            .get()
    }

    pub fn find_owner_pid(&self) -> Option<u32> {
        self.call_bus("GetConnectionUnixProcessID", &(NAME,).to_variant())?
            .child_value(0)
            .get()
    }
}

impl KeySource for SecretService {
    fn is_absent(&self) -> bool {
        let has_owner = self.has_owner();
        let activatable_names = self
            .call_bus("ListActivatableNames", &().to_variant())
            .and_then(|reply| reply.child_value(0).get::<Vec<String>>());
        has_owner == Some(false)
            && activatable_names.is_some_and(|names| names.iter().all(|name| name != NAME))
    }

    fn look_up(&self) -> KeyLookup {
        self.try_look_up().unwrap_or(KeyLookup::Locked)
    }

    fn store(&self, key: &Key) -> io::Result<()> {
        self.try_store(key)
            .ok_or_else(|| io::Error::other("the keyring did not take the encryption key"))
    }

    fn watch(&self, on_change: Box<dyn Fn()>) {
        let Some(bus) = &self.bus else {
            return;
        };
        let on_change: Rc<dyn Fn()> = on_change.into();
        gio::bus_watch_name_on_connection(
            bus,
            NAME,
            gio::BusNameWatcherFlags::NONE,
            {
                let on_change = on_change.clone();
                move |_, _, _| on_change()
            },
            |_, _| (),
        );
        let signals = [
            (SERVICE, None, None),
            (PROPERTIES, Some("PropertiesChanged"), Some(COLLECTION)),
        ];
        for (interface, member, changed_interface) in signals {
            let on_change = on_change.clone();
            std::mem::forget(bus.subscribe_to_signal(
                Some(NAME),
                Some(interface),
                member,
                None,
                changed_interface,
                gio::DBusSignalFlags::NONE,
                move |_| on_change(),
            ));
        }
    }
}

fn read_paths(paths: &Variant) -> Vec<String> {
    paths
        .iter()
        .filter_map(|path| path.str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::glib::{self, variant::ObjectPath};
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex, MutexGuard};

    const LOGIN: &str = "/org/freedesktop/secrets/collection/login";
    const OTHER: &str = "/org/freedesktop/secrets/collection/other";
    const BUS_CONFIG: &str = "<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>\
        <policy context='default'><allow send_destination='*' eavesdrop='true'/>\
        <allow eavesdrop='true'/><allow own='*'/></policy></busconfig>";
    const INTROSPECTION: &str = "<node>
      <interface name='org.freedesktop.Secret.Service'>
        <method name='OpenSession'><arg type='s' direction='in'/><arg type='v' direction='in'/>
          <arg type='v' direction='out'/><arg type='o' direction='out'/></method>
        <method name='ReadAlias'><arg type='s' direction='in'/><arg type='o' direction='out'/></method>
        <property name='Collections' type='ao' access='read'/>
      </interface>
      <interface name='org.freedesktop.Secret.Session'><method name='Close'/></interface>
      <interface name='org.freedesktop.Secret.Prompt'><method name='Dismiss'/></interface>
      <interface name='org.freedesktop.Secret.Collection'>
        <method name='SearchItems'><arg type='a{ss}' direction='in'/><arg type='ao' direction='out'/></method>
        <method name='CreateItem'><arg type='a{sv}' direction='in'/><arg type='(oayays)' direction='in'/>
          <arg type='b' direction='in'/><arg type='o' direction='out'/><arg type='o' direction='out'/></method>
        <property name='Locked' type='b' access='read'/>
      </interface>
      <interface name='org.freedesktop.Secret.Item'>
        <method name='GetSecret'><arg type='o' direction='in'/><arg type='(oayays)' direction='out'/></method>
        <property name='Created' type='t' access='read'/>
      </interface>
    </node>";

    struct FakeItem {
        created_secs: u64,
        secret: Vec<u8>,
    }

    #[derive(Default)]
    struct FakeKeyring {
        items: Vec<FakeItem>,
        is_login_locked: bool,
        is_other_locked: bool,
        lacks_default: bool,
        needs_prompt: bool,
        dismissal_count: u32,
        open_session_count: i32,
        attributes: HashMap<String, String>,
    }

    impl FakeKeyring {
        fn answer(&mut self, method: &str, arguments: &Variant, path: &str) -> Variant {
            let object = |path: &str| ObjectPath::try_from(path.to_owned()).unwrap();
            let session = object("/org/freedesktop/secrets/session/1");
            match method {
                "OpenSession" => {
                    self.open_session_count += 1;
                    ("".to_variant(), session).to_variant()
                }
                "Close" => {
                    self.open_session_count -= 1;
                    ().to_variant()
                }
                "ReadAlias" if self.lacks_default => (object("/"),).to_variant(),
                "ReadAlias" => (object(LOGIN),).to_variant(),
                "SearchItems" => {
                    assert_eq!(
                        arguments.child_value(0).get::<HashMap<String, String>>(),
                        Some(HashMap::from(
                            KEY_ATTRIBUTES.map(|(name, value)| (name.to_owned(), value.to_owned()))
                        ))
                    );
                    let items: Vec<ObjectPath> = (0..self.items.len())
                        .filter(|_| path == LOGIN)
                        .map(|index| object(&format!("{LOGIN}/{index}")))
                        .collect();
                    (items,).to_variant()
                }
                "CreateItem" if self.needs_prompt => {
                    (object("/"), object("/org/freedesktop/secrets/prompt/1")).to_variant()
                }
                "CreateItem" => {
                    let properties: HashMap<String, Variant> =
                        arguments.child_value(0).get().unwrap();
                    self.attributes = properties[&format!("{ITEM}.Attributes")].get().unwrap();
                    self.items.push(FakeItem {
                        created_secs: 50,
                        secret: arguments.child_value(1).child_value(2).get().unwrap(),
                    });
                    (
                        object(&format!("{LOGIN}/{}", self.items.len() - 1)),
                        object("/"),
                    )
                        .to_variant()
                }
                "GetSecret" => {
                    let index: usize = path.rsplit('/').next().unwrap().parse().unwrap();
                    let secret = self.items[index].secret.clone();
                    ((session, Vec::<u8>::new(), secret, "text/plain"),).to_variant()
                }
                "Dismiss" => {
                    self.dismissal_count += 1;
                    ().to_variant()
                }
                _ => unreachable!("{method}"),
            }
        }

        fn read(&self, property: &str, path: &str) -> Variant {
            match property {
                "Collections" => [LOGIN, OTHER]
                    .map(|path| ObjectPath::try_from(path.to_owned()).unwrap())
                    .to_vec()
                    .to_variant(),
                "Locked" if path == LOGIN => self.is_login_locked.to_variant(),
                "Locked" => self.is_other_locked.to_variant(),
                "Created" => {
                    let index: usize = path.rsplit('/').next().unwrap().parse().unwrap();
                    self.items[index].created_secs.to_variant()
                }
                _ => unreachable!("{property}"),
            }
        }
    }

    struct PrivateBus {
        daemon: Child,
        address: String,
        config: std::path::PathBuf,
        keyring: Arc<Mutex<FakeKeyring>>,
    }

    impl PrivateBus {
        fn start(name: &str) -> Self {
            Self::start_with_config(name, BUS_CONFIG)
        }

        fn start_with_config(name: &str, bus_config: &str) -> Self {
            let config = std::env::temp_dir()
                .join(format!("proscenio-bus-{name}-{}.conf", std::process::id()));
            std::fs::write(&config, bus_config).unwrap();
            let mut daemon = Command::new("dbus-daemon")
                .arg(format!("--config-file={}", config.display()))
                .args(["--nofork", "--print-address"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut address = String::new();
            BufReader::new(daemon.stdout.take().unwrap())
                .read_line(&mut address)
                .unwrap();
            PrivateBus {
                daemon,
                address: address.trim().to_owned(),
                config,
                keyring: Arc::default(),
            }
        }

        fn connect(address: &str) -> gio::DBusConnection {
            gio::DBusConnection::for_address_sync(
                address,
                gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                    | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
                None,
                gio::Cancellable::NONE,
            )
            .unwrap()
        }

        fn serve_keyring(&self) {
            let (address, keyring) = (self.address.clone(), self.keyring.clone());
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let context = glib::MainContext::new();
                context
                    .with_thread_default(|| {
                        let bus = Self::connect(&address);
                        export(&bus, &keyring);
                        bus.call_sync(
                            Some(BUS_NAME),
                            BUS_PATH,
                            BUS_NAME,
                            "RequestName",
                            Some(&(NAME, 0u32).to_variant()),
                            None,
                            gio::DBusCallFlags::NONE,
                            -1,
                            gio::Cancellable::NONE,
                        )
                        .unwrap();
                        sender.send(()).unwrap();
                        glib::MainLoop::new(Some(&context), false).run();
                    })
                    .unwrap();
            });
            receiver.recv().unwrap();
        }

        fn build_service(&self) -> SecretService {
            SecretService::new(Some(Self::connect(&self.address)))
        }

        fn keyring(&self) -> MutexGuard<'_, FakeKeyring> {
            self.keyring.lock().unwrap()
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
            let _ = std::fs::remove_file(&self.config);
        }
    }

    fn export(bus: &gio::DBusConnection, keyring: &Arc<Mutex<FakeKeyring>>) {
        let node = gio::DBusNodeInfo::for_xml(INTROSPECTION).unwrap();
        let objects = [
            (PATH.to_owned(), SERVICE),
            (
                format!("{PATH}/session/1"),
                "org.freedesktop.Secret.Session",
            ),
            (format!("{PATH}/prompt/1"), "org.freedesktop.Secret.Prompt"),
            (LOGIN.to_owned(), COLLECTION),
            (OTHER.to_owned(), COLLECTION),
            (format!("{LOGIN}/0"), ITEM),
            (format!("{LOGIN}/1"), ITEM),
            (format!("{LOGIN}/2"), ITEM),
        ];
        for (path, interface) in objects {
            let (methods_keyring, properties_keyring) = (keyring.clone(), keyring.clone());
            bus.register_object(&path, &node.lookup_interface(interface).unwrap())
                .method_call(move |_, _, path, _, method, arguments, invocation| {
                    let reply = methods_keyring
                        .lock()
                        .unwrap()
                        .answer(method, &arguments, path);
                    invocation.return_value(Some(&reply));
                })
                .property(move |_, _, path, _, property| {
                    properties_keyring.lock().unwrap().read(property, path)
                })
                .build()
                .unwrap();
        }
    }

    fn describe(lookup: KeyLookup) -> String {
        match lookup {
            KeyLookup::Unlocked {
                keys,
                has_locked_collection,
            } => {
                let first_bytes: Vec<u8> = keys.iter().map(|key| key.as_bytes()[0]).collect();
                format!("{first_bytes:?} {has_locked_collection}")
            }
            KeyLookup::Locked => "locked".to_owned(),
        }
    }

    fn build_item(created_secs: u64, byte: u8, length: usize) -> FakeItem {
        FakeItem {
            created_secs,
            secret: vec![byte; length],
        }
    }

    #[test]
    fn a_bus_without_the_service_has_none_and_a_broken_bus_counts_as_locked() {
        let bus = PrivateBus::start("absent");
        let service = bus.build_service();
        assert!(service.is_absent());
        assert_eq!(describe(service.look_up()), "locked");
        bus.serve_keyring();
        assert!(!service.is_absent());

        let disconnected_service = SecretService::new(None);
        assert!(!disconnected_service.is_absent());
        assert_eq!(describe(disconnected_service.look_up()), "locked");
    }

    #[test]
    fn a_service_that_can_be_started_is_not_absent_even_when_it_fails() {
        let folder =
            std::env::temp_dir().join(format!("proscenio-bus-services-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("secrets.service"),
            format!("[D-BUS Service]\nName={NAME}\nExec=/bin/false\n"),
        )
        .unwrap();
        let service_folder = format!("<servicedir>{}</servicedir></busconfig>", folder.display());
        let bus = PrivateBus::start_with_config(
            "activatable",
            &BUS_CONFIG.replace("</busconfig>", &service_folder),
        );
        let service = bus.build_service();
        assert!(!service.is_absent());
        assert_eq!(describe(service.look_up()), "locked");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_stored_key_is_found_again_under_its_attributes() {
        let bus = PrivateBus::start("store");
        bus.serve_keyring();
        let service = bus.build_service();
        assert_eq!(describe(service.look_up()), "[] false");
        service.store(&Key::from_secret(&[9; 32]).unwrap()).unwrap();
        assert_eq!(describe(service.look_up()), "[9] false");
        assert_eq!(bus.keyring().attributes["application"], "proscenio");
        assert_eq!(bus.keyring().attributes["purpose"], "file-encryption");
        assert_eq!(bus.keyring().open_session_count, 0);
    }

    #[test]
    fn only_an_open_default_collection_without_the_key_counts_as_missing() {
        let bus = PrivateBus::start("states");
        bus.serve_keyring();
        let service = bus.build_service();
        bus.keyring().is_other_locked = true;
        assert_eq!(describe(service.look_up()), "[] true");
        bus.keyring().is_login_locked = true;
        assert_eq!(describe(service.look_up()), "locked");
        bus.keyring().is_login_locked = false;
        bus.keyring().lacks_default = true;
        assert_eq!(describe(service.look_up()), "locked");
        bus.keyring().lacks_default = false;
        bus.keyring().items = vec![build_item(1, 5, 31)];
        assert_eq!(describe(service.look_up()), "locked");
    }

    #[test]
    fn the_oldest_key_comes_first_and_an_item_of_another_length_is_skipped() {
        let bus = PrivateBus::start("order");
        bus.serve_keyring();
        let service = bus.build_service();
        bus.keyring().items = vec![
            build_item(20, 2, 32),
            build_item(5, 7, 31),
            build_item(10, 1, 32),
        ];
        assert_eq!(describe(service.look_up()), "[1, 2] false");
    }

    #[test]
    fn a_keyring_that_wants_to_prompt_is_turned_down() {
        let bus = PrivateBus::start("prompt");
        bus.serve_keyring();
        let service = bus.build_service();
        bus.keyring().needs_prompt = true;
        assert!(service.store(&Key::from_secret(&[9; 32]).unwrap()).is_err());
        assert_eq!(bus.keyring().dismissal_count, 1);
        assert!(bus.keyring().items.is_empty());
    }
}
