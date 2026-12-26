//! What the lines between psboot and a plugin carry.
#[cfg(doc)]
use crate::Plugin;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Something to pick: in a plugin's [`Item`]s, or in a list it shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// What [`Plugin::picked`] is told. `auto-` and more is an id systemd-boot has too ("auto-windows"), by which bootctl,
    /// systemctl and psboot.entry= ask for it.
    pub id: String,
    pub title: String,
    /// What more there is to say of it, shown for the one picked.
    pub sub: String,
    /// Short, at the end of its row: a size, a state.
    pub value: String,
    /// A theme's icon id ("folder", "disk", "wifi"...).
    pub icon: String,
    /// Grey.
    pub off: bool,
    pub role: Role,
    pub os: Os,
}

/// What an item does that psboot has a key, and loader.conf a setting, for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum Role {
    #[default]
    None,
    Restart,
    /// Into the firmware's setup.
    Firmware,
    PowerOff,
    /// An EFI shell.
    Shell,
}

/// The system an item starts. Windows and macOS are what psboot restarts into.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum Os {
    #[default]
    None,
    Linux,
    Windows,
    MacOs,
}

pub(crate) const ROLES: [(Role, &str); 4] =
    [(Role::Restart, "restart"), (Role::Firmware, "firmware"), (Role::PowerOff, "poweroff"), (Role::Shell, "shell")];

pub(crate) const SYSTEMS: [(Os, &str); 3] = [(Os::Linux, "linux"), (Os::Windows, "windows"), (Os::MacOs, "macos")];

/// Where in the menu items go. A plugin has none for a place it does not know.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Place {
    /// After the entries.
    Entries,
    Advanced,
    /// Small icons in the corner, and rows of Settings with [`Item::sub`] at their end; asked again each second.
    Corner,
    /// In Advanced's Power menu.
    Power,
    /// In the menu of this id, after its own: [`Place::NETWORK`], [`Place::SETTINGS`]. Others may come and go.
    Menu(String),
}

const PLACES: [(Place, &str); 4] =
    [(Place::Entries, "entries"), (Place::Advanced, "advanced"), (Place::Corner, "corner"), (Place::Power, "power")];

impl Place {
    /// The Network menu's id.
    pub const NETWORK: &str = "network";
    /// That of Advanced's Settings.
    pub const SETTINGS: &str = "settings";

    /// As the hooks name it: "entries", or a menu's id.
    pub fn name(&self) -> &str {
        match self {
            Place::Menu(id) => id,
            _ => PLACES.iter().find(|p| p.0 == *self).map_or("", |p| p.1),
        }
    }
}

impl From<&str> for Place {
    fn from(s: &str) -> Place {
        PLACES.iter().find(|p| p.1 == s).map_or_else(|| Place::Menu(s.into()), |p| p.0.clone())
    }
}

/// A root: one psboot found (`dev` its device, `spec` as psboot.root= names it), or one a plugin adds, `dev` a
/// directory of BLS entries (loader/entries/*.conf) and the files they name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Root {
    pub dev: String,
    pub spec: String,
    pub name: String,
    /// A theme's icon id, for one a plugin adds.
    pub icon: String,
}

/// The entry about to boot. psboot takes `kernel`, `initrd`, `options` and `extra` back as [`Plugin::prepare`] leaves
/// them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Boot {
    pub dev: String,
    pub spec: String,
    pub id: String,
    pub title: String,
    pub kernel: String,
    pub initrd: String,
    /// The entry's own, as edited in the menu.
    pub options: Vec<String>,
    /// From psboot's command line and the plugins.
    pub extra: Vec<String>,
}

/// What [`crate::boot`] starts.
#[derive(Clone, Debug, PartialEq)]
pub enum Kernel {
    /// A kernel or a UKI.
    File(String),
    /// The UKI the running psboot was started from.
    Own,
    /// The one that runs, without a kexec: the one archive of [`Launch::initrd`] is put over psboot's initramfs, and
    /// its /init takes psboot's place.
    Running,
}

/// What a plugin has psboot boot.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub title: String,
    pub kernel: Kernel,
    /// Put one after another; a UKI's after its own and what psboot adds to it.
    pub initrd: Vec<String>,
    /// The kernel arguments; None: a UKI's own, none for a kernel. Not for [`Kernel::Running`].
    pub options: Option<Vec<String>>,
    /// The device its system is on, where there is one.
    pub root: String,
}

impl Launch {
    /// `kernel` with nothing else.
    pub fn new(title: &str, kernel: Kernel) -> Launch {
        Launch { title: title.into(), kernel, initrd: Vec::new(), options: None, root: String::new() }
    }
}

/// What picking an item brought.
#[derive(Debug, PartialEq)]
pub enum Picked {
    Nothing,
    Roots(Vec<Root>),
    /// The disks changed: psboot scans them again.
    Rescan,
}

#[derive(Debug, PartialEq)]
pub enum Hook {
    Early,
    Scanning { dev: String, root: String },
    Scanned(Vec<Root>),
    Roots,
    Arguments(Vec<Root>),
    Start,
    Items(Place),
    Picked(Place, String),
    Prepare(Boot),
    Stop,
    Kexec,
    Thread(String),
    Get { url: String, to: String, max: u64, headers: Vec<String> },
    Address(String),
    Offers(String),
    Open(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// Not the plugin's, or a hook it does not know.
    None,
    Done,
    Roots(Vec<Root>),
    Words(Vec<String>),
    Items(Vec<Item>),
    Rescan,
    Boot(Boot),
    Size(u64),
    Error(String),
    Status(Status),
}

/// A server's answer that is no success.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub code: u16,
    /// Its WWW-Authenticate header.
    pub authenticate: Option<String>,
}

/// Why a download failed; the URL is not in it.
#[derive(Clone, Debug, PartialEq)]
pub enum GetError {
    Status(Status),
    Other(String),
}

impl core::fmt::Display for GetError {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            GetError::Status(s) => write!(f, "HTTP {}", s.code),
            GetError::Other(e) => f.write_str(e),
        }
    }
}

impl From<String> for GetError {
    fn from(e: String) -> GetError {
        GetError::Other(e)
    }
}

impl From<&str> for GetError {
    fn from(e: &str) -> GetError {
        GetError::Other(e.into())
    }
}

impl From<GetError> for String {
    fn from(e: GetError) -> String {
        e.to_string()
    }
}

/// A disk psboot found a file system on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    pub dev: String,
    pub label: String,
    /// "ext4", "vfat"...
    pub fs: String,
    pub uuid: String,
}

/// A whole disk the kernel has, blank or not: no loop, RAM, device mapper, MD or optical one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drive {
    /// The kernel's name: "sda", "nvme0n1"; its node is /dev/<name>.
    pub name: String,
    /// Bytes.
    pub size: u64,
    /// Its logical sector size.
    pub sector: u64,
    pub removable: bool,
    /// On a USB bus.
    pub usb: bool,
    /// sysfs' model text; empty where it has none.
    pub model: String,
    /// psboot's own directory is on it: the disk psboot was started from, as far as psboot knows.
    pub psboot: bool,
    /// "gpt", "mbr" or "" for none.
    pub table: String,
    /// A GPT's room for partitions, in bytes from the disk's start: from its first usable LBA to after its last.
    pub first: u64,
    pub end: u64,
    /// A file system on the whole disk ("vfat"...), and its label.
    pub fs: String,
    pub label: String,
    pub parts: Vec<Part>,
}

/// A partition of a [`Drive`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub n: u32,
    /// Bytes from the disk's start, and its size in bytes.
    pub start: u64,
    pub size: u64,
    /// A GPT's name.
    pub name: String,
    /// A GPT's type GUID, an MBR's type as two hex digits ("83").
    pub kind: String,
    /// The file system on it ("ext4"...), and its label, where psboot knows them.
    pub fs: String,
    pub label: String,
}

/// psboot's answers.
#[derive(Debug, PartialEq)]
pub enum ToPlugin {
    /// A call this psboot does not have.
    Unknown,
    /// Item n of the list shown.
    Chose(usize),
    Typed(String),
    Items(Vec<Item>),
    /// Esc on a list or prompt.
    Back,
    Ok,
    Error(String),
    /// A download the server refused.
    Status(Status),
    Disks(Vec<Disk>),
    Drives(Vec<Drive>),
    /// Where a disk was mounted, a UKI's cmdline, an address.
    Text(String),
    /// A download's bytes.
    Size(u64),
}

/// What a plugin says.
#[derive(Debug, PartialEq)]
pub enum FromPlugin {
    /// Runs [`Plugin::thread`] with this id on a thread of its own.
    Spawn(String),
    /// A host's IPv4 address, once the network is up; answered by Text or Error.
    Resolve(String),
    /// A list to pick one of; answered by Chose or Back.
    Choose {
        head: String,
        items: Vec<Item>,
        default: usize,
    },
    /// Text to type, starting as `text`; `secret` shows dots. Answered by Typed or Back.
    Ask {
        label: String,
        note: String,
        text: String,
        secret: bool,
    },
    /// Shown until the next message.
    Busy {
        text: String,
        note: String,
    },
    /// Shown until a key; answered by Ok.
    Tell {
        label: String,
        note: String,
    },
    /// The disks with a file system.
    Disks,
    /// Every whole disk, blank ones too; answered by Drives.
    Drives,
    /// Mounts a disk read-only (unmounted as psboot ends), or an image file on a disk it mounted (an ISO);
    /// answered by Text or Error.
    Mount(String),
    /// The cmdline of a UKI, None: of the one the running psboot was started from; answered by Text or Error.
    Uki(Option<String>),
    /// Boot this; answered by Error when it cannot.
    Boot(Launch),
    /// [`Plugin::get`] by psboot or the plugin that takes the URL: http://, tftp://, https:// with that plugin.
    /// Answered by Size, Status or Error.
    Get {
        url: String,
        to: String,
        max: u64,
        headers: Vec<String>,
    },
    Log(String),
    /// Stops psboot and restarts the machine; answered by Error when it cannot.
    Restart,
    /// The item of the first other plugin that offers to open a file ([`Plugin::offers`]); answered by Items, none when
    /// no plugin does.
    Offers(String),
    /// Has another plugin open a file ([`Plugin::open`]); answered by Ok when one took it, else Error.
    Open(String),
    /// Whether a typed boot ([`Boot`](FromPlugin::Boot) of what is not a menu entry) is allowed: Ok, or Error with
    /// why not (Secure Boot).
    MayBoot,
    /// The plugin panicked: psboot ends.
    Panic(String),
}
