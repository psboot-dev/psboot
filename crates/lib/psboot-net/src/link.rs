//! Links up, DHCP's lease on one, and what http and tftp share.
use crate::dhcp::{self, Lease};
use crate::url::{self, Bad};
use std::{
    fs, io,
    net::Ipv4Addr,
    path::Path,
    sync::Mutex,
    thread::sleep,
    time::{Duration, Instant},
};

static STATUS: Mutex<String> = Mutex::new(String::new());
static LEASE: Mutex<Option<Leased>> = Mutex::new(None);

/// A lease, and what the kernel counted of its link's carrier when it was asked for: another count is a cable pulled
/// or another network joined since.
#[derive(Clone)]
struct Leased {
    link: String,
    lease: Lease,
    changes: Option<u64>,
}

/// For the menu: what the network is doing.
pub fn status() -> String {
    STATUS.lock().map(|s| s.clone()).unwrap_or_default()
}

fn set(s: String) {
    if let Ok(mut st) = STATUS.lock() {
        *st = s;
    }
}

/// [`url::split`], its error one that names the URL.
pub(crate) fn split<'a>(url: &'a str, scheme: &str, port: u16) -> io::Result<(String, u16, &'a str)> {
    let what = |bad| match bad {
        Bad::Scheme => format!("only {scheme}://"),
        Bad::Port => "port".into(),
        Bad::Host => "host".into(),
    };
    url::split(url, scheme, port)
        .map_err(|b| io::Error::new(io::ErrorKind::InvalidInput, format!("{url}: {}", what(b))))
}

/// From /dev/urandom, which does not wait for the pool early in boot as getrandom(2) may.
pub(crate) fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    io::Read::read_exact(&mut fs::File::open("/dev/urandom")?, &mut b)?;
    Ok(b)
}

/// What `get` writes, into the file `to`; a partial one is removed.
pub(crate) fn save(to: &Path, get: impl FnOnce(&mut dyn io::Write) -> io::Result<u64>) -> io::Result<u64> {
    if let Some(d) = to.parent() {
        fs::create_dir_all(d)?;
    }
    let mut out = io::BufWriter::new(fs::File::create(to)?);
    let r = get(&mut out).and_then(|n| io::Write::flush(&mut out).map(|_| n));
    if r.is_err() {
        let _ = fs::remove_file(to);
    }
    r
}

/// The interface and lease once there is one, for as long as its link stays up.
pub fn lease() -> Option<(String, Lease)> {
    let l = LEASE.lock().ok()?.clone()?;
    let holds = l.holds(carrier(&l.link), changes(&l.link), address(&l.link));
    holds.then_some((l.link, l.lease))
}

impl Leased {
    /// Whether it is still good on a link with this carrier, this count of its changes and this address.
    fn holds(&self, carrier: bool, changes: Option<u64>, address: Option<Ipv4Addr>) -> bool {
        carrier && changes == self.changes && address == Some(self.lease.ip)
    }
}

/// Lets go of a lease whose link was lost, its address too, so that the link is asked again.
fn drop_lost() {
    if lease().is_some() {
        return;
    }
    if let Some(l) = LEASE.lock().unwrap().take()
        && address(&l.link) == Some(l.lease.ip)
    {
        let _ = set_addr(&l.link, libc::SIOCSIFADDR, Ipv4Addr::UNSPECIFIED);
    }
}

fn carrier(i: &str) -> bool {
    fs::read_to_string(format!("/sys/class/net/{i}/carrier")).is_ok_and(|c| c.trim() == "1")
}

fn changes(i: &str) -> Option<u64> {
    fs::read_to_string(format!("/sys/class/net/{i}/carrier_changes")).ok()?.trim().parse().ok()
}

/// Ethernet and Wi-Fi interfaces, not bridges or tunnels; a paravirtual
/// one (unkernel's) has no device in sysfs.
fn ethernet(p: &Path) -> bool {
    fs::read_to_string(p.join("type")).is_ok_and(|t| t.trim() == "1")
        && !p.join("bridge").exists()
        && !p.join("tun_flags").exists()
}

/// The Ethernet and Wi-Fi interfaces `keep` takes by their directories in sysfs, in the order of their names.
fn interfaces(keep: impl Fn(&Path) -> bool) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| ethernet(&e.path()) && keep(&e.path()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// The Ethernet and Wi-Fi interfaces nothing else has given an address.
fn links() -> Vec<String> {
    interfaces(|_| true).into_iter().filter(|i| !addressed(i)).collect()
}

/// The Wi-Fi ones of them.
pub fn wireless() -> Vec<String> {
    interfaces(|p| p.join("wireless").exists()).into_iter().filter(|i| !addressed(i)).collect()
}

/// A wired link with a cable in, if any. The menu's icons each ask every second: looked for twice a second at most.
pub fn wired() -> Option<String> {
    static LAST: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if let Some((at, w)) = &*last
        && at.elapsed() < Duration::from_millis(500)
    {
        return w.clone();
    }
    let cabled = |p: &Path| fs::read_to_string(p.join("carrier")).is_ok_and(|c| c.trim() == "1");
    let w = interfaces(|p| !p.join("wireless").exists() && cabled(p)).into_iter().next();
    *last = Some((Instant::now(), w.clone()));
    w
}

/// Whether something other than psboot gave an Ethernet or Wi-Fi interface an address (a browser's host).
pub fn configured() -> bool {
    let ours = LEASE.lock().ok().and_then(|l| Some(l.as_ref()?.link.clone()));
    let theirs = |i: &String| ours.as_ref() != Some(i);
    interfaces(|_| true).iter().any(|i| theirs(i) && addressed(i))
}

/// Brings the wired links up as their drivers come within `wait`, so [`wired`] sees a cable; asks the network
/// nothing.
pub fn cables(wait: Duration) {
    let end = Instant::now() + wait;
    let mut tried = vec![];
    while Instant::now() < end {
        for i in interfaces(|p| !p.join("wireless").exists()) {
            if !tried.contains(&i) {
                let _ = link_up(&i);
                tried.push(i);
            }
        }
        sleep(Duration::from_millis(250));
    }
}

/// How long one link with a carrier is asked for a lease before the next one is.
const DHCP_TURN: Duration = Duration::from_secs(8);

/// The link to ask after `last`: the links with a carrier take turns, in the order of their names.
fn next_turn<'a>(cabled: &'a [String], last: Option<&str>) -> Option<&'a String> {
    let after = last.and_then(|l| cabled.iter().position(|c| c == l)).map_or(0, |p| p + 1);
    cabled.get(after).or(cabled.first())
}

/// Brings the links up and takes the first lease one gets within `wait`,
/// waiting for a driver and a cable or an association meanwhile.
pub fn up(wait: Duration) -> Option<(String, Lease)> {
    drop_lost();
    let end = Instant::now() + wait;
    let mut tried = vec![];
    let mut last: Option<String> = None;
    while Instant::now() < end {
        for i in links() {
            if !tried.contains(&i) {
                let _ = link_up(&i);
                tried.push(i);
            }
        }
        let cabled: Vec<String> = tried.iter().filter(|i| carrier(i)).cloned().collect();
        if let Some(i) = next_turn(&cabled, last.as_deref()).cloned() {
            set(format!("{i}: asking for an address"));
            last = Some(i.clone());
            // A DHCP exchange takes a while: a few seconds, if the caller has as long.
            let left =
                end.saturating_duration_since(Instant::now()).max(Duration::from_secs(4).min(wait)).min(DHCP_TURN);
            let changes = changes(&i);
            match configure(&i, left) {
                Ok(l) => {
                    set(format!("{i}: {}", l.ip));
                    *LEASE.lock().unwrap() = Some(Leased { link: i.clone(), lease: l.clone(), changes });
                    return Some((i, l));
                }
                Err(e) => set(format!("{i}: {e}")),
            }
        } else if !tried.is_empty() {
            set("no link".into());
        }
        sleep(Duration::from_millis(250));
    }
    None
}

fn configure(i: &str, wait: Duration) -> io::Result<Lease> {
    let (index, mac) = (index(i)?, mac(i)?);
    let l = dhcp::lease(index, mac, wait)?;
    set_addr(i, libc::SIOCSIFADDR, l.ip)?;
    let routed =
        set_addr(i, libc::SIOCSIFNETMASK, l.mask).and_then(|_| l.router.map_or(Ok(()), |r| default_route(i, &l, r)));
    if let Err(e) = routed {
        // The address 0.0.0.0 takes it off, so the link is asked again and not taken for someone else's.
        let _ = set_addr(i, libc::SIOCSIFADDR, Ipv4Addr::UNSPECIFIED);
        return Err(e);
    }
    let ns: String = l.dns.iter().map(|d| format!("nameserver {d}\n")).collect();
    fs::create_dir_all("/etc").ok();
    let _ = fs::write("/etc/resolv.conf", ns);
    Ok(l)
}

fn index(i: &str) -> io::Result<i32> {
    fs::read_to_string(format!("/sys/class/net/{i}/ifindex"))?.trim().parse().map_err(io::Error::other)
}

pub fn mac(i: &str) -> io::Result<[u8; 6]> {
    let s = fs::read_to_string(format!("/sys/class/net/{i}/address"))?;
    let b: Vec<u8> = s.trim().split(':').filter_map(|x| u8::from_str_radix(x, 16).ok()).collect();
    b.try_into().map_err(|_| io::Error::other(format!("{i}: no MAC address")))
}

fn ifreq(i: &str) -> libc::ifreq {
    let mut r: libc::ifreq = unsafe { std::mem::zeroed() };
    for (d, s) in r.ifr_name.iter_mut().zip(i.bytes().take(libc::IFNAMSIZ - 1)) {
        *d = s as libc::c_char;
    }
    r
}

fn ioctl(req: libc::Ioctl, arg: *mut libc::c_void) -> io::Result<()> {
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let r = unsafe { libc::ioctl(fd, req, arg) };
    let e = io::Error::last_os_error();
    unsafe { libc::close(fd) };
    if r < 0 { Err(e) } else { Ok(()) }
}

fn addressed(i: &str) -> bool {
    address(i).is_some()
}

fn address(i: &str) -> Option<Ipv4Addr> {
    let mut r = ifreq(i);
    ioctl(libc::SIOCGIFADDR as _, (&raw mut r).cast()).ok()?;
    // As in set_addr.
    let a = unsafe { (&raw const r.ifr_ifru.ifru_addr).cast::<libc::sockaddr_in>().read() };
    Some(u32::from_be(a.sin_addr.s_addr).into())
}

fn link_up(i: &str) -> io::Result<()> {
    let mut r = ifreq(i);
    ioctl(libc::SIOCGIFFLAGS as _, (&raw mut r).cast())?;
    unsafe { r.ifr_ifru.ifru_flags |= libc::IFF_UP as libc::c_short };
    ioctl(libc::SIOCSIFFLAGS as _, (&raw mut r).cast())
}

fn sin(a: Ipv4Addr) -> libc::sockaddr_in {
    let mut s: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    s.sin_family = libc::AF_INET as _;
    s.sin_addr.s_addr = u32::from(a).to_be();
    s
}

fn set_addr(i: &str, req: libc::c_ulong, a: Ipv4Addr) -> io::Result<()> {
    let mut r = ifreq(i);
    // The union's sockaddr is as big as a sockaddr_in, and aligned for one.
    unsafe { (&raw mut r.ifr_ifru.ifru_addr).cast::<libc::sockaddr_in>().write(sin(a)) };
    ioctl(req as _, (&raw mut r).cast())
}

/// struct rtentry, which the libc crate has for musl only; its sockaddrs as the sockaddr_ins they hold.
#[repr(C)]
struct RtEntry {
    pad1: libc::c_ulong,
    dst: libc::sockaddr_in,
    gateway: libc::sockaddr_in,
    genmask: libc::sockaddr_in,
    flags: libc::c_ushort,
    pad2: libc::c_short,
    pad3: libc::c_ulong,
    pad4: *mut libc::c_void,
    metric: libc::c_short,
    dev: *mut libc::c_char,
    mtu: libc::c_ulong,
    window: libc::c_ulong,
    irtt: libc::c_ushort,
}

/// Whether `r` is in the subnet of `l`.
fn on_link(l: &Lease, r: Ipv4Addr) -> bool {
    (u32::from(l.ip) ^ u32::from(r)) & u32::from(l.mask) == 0
}

/// A route by the router `via`; one outside the subnet (a /32 lease) needs a route to itself first.
fn default_route(i: &str, l: &Lease, via: Ipv4Addr) -> io::Result<()> {
    const ANY: Ipv4Addr = Ipv4Addr::UNSPECIFIED;
    if !on_link(l, via) {
        route(i, via, Ipv4Addr::BROADCAST, ANY, libc::RTF_HOST)?;
    }
    route(i, ANY, ANY, via, libc::RTF_GATEWAY)
}

fn route(i: &str, dst: Ipv4Addr, mask: Ipv4Addr, via: Ipv4Addr, kind: libc::c_ushort) -> io::Result<()> {
    let mut dev = ifreq(i).ifr_name;
    let mut rt = RtEntry {
        pad1: 0,
        dst: sin(dst),
        gateway: sin(via),
        genmask: sin(mask),
        flags: libc::RTF_UP | kind,
        pad2: 0,
        pad3: 0,
        pad4: std::ptr::null_mut(),
        metric: 0,
        dev: dev.as_mut_ptr(),
        mtu: 0,
        window: 0,
        irtt: 0,
    };
    match ioctl(libc::SIOCADDRT as _, (&raw mut rt).cast()) {
        Err(e) if e.raw_os_error() == Some(libc::EEXIST) => Ok(()),
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_take_turns() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let two = l(&["eth0", "wlan0"]);
        assert_eq!(next_turn(&two, None).unwrap(), "eth0");
        assert_eq!(next_turn(&two, Some("eth0")).unwrap(), "wlan0");
        assert_eq!(next_turn(&two, Some("wlan0")).unwrap(), "eth0");
        // One that lost its carrier: from the first again.
        assert_eq!(next_turn(&two, Some("eth1")).unwrap(), "eth0");
        assert_eq!(next_turn(&l(&["eth0"]), Some("eth0")).unwrap(), "eth0");
        assert_eq!(next_turn(&[], Some("eth0")), None);
    }

    fn leased(ip: [u8; 4], mask: [u8; 4]) -> Lease {
        let (ip, mask) = (ip.into(), mask.into());
        Lease { ip, mask, router: None, dns: vec![], server: None, bootfile: None, next: None }
    }

    #[test]
    fn a_lease_goes_with_its_link() {
        let l = Leased { link: "eth0".into(), lease: leased([10, 0, 0, 5], [255, 255, 255, 0]), changes: Some(3) };
        let ip = Some(l.lease.ip);
        assert!(l.holds(true, Some(3), ip));
        assert!(!l.holds(false, Some(4), ip));
        // Back up, maybe on another network.
        assert!(!l.holds(true, Some(5), ip));
        assert!(!l.holds(true, Some(3), None));
        assert!(!l.holds(true, Some(3), Some([10, 0, 0, 6].into())));
    }

    #[test]
    fn routers_on_the_link() {
        let on = |ip, mask, r: [u8; 4]| on_link(&leased(ip, mask), r.into());
        assert!(on([192, 168, 1, 7], [255, 255, 255, 0], [192, 168, 1, 1]));
        assert!(!on([192, 168, 1, 7], [255, 255, 255, 0], [192, 168, 2, 1]));
        assert!(!on([10, 1, 2, 3], [255; 4], [10, 1, 2, 1]));
    }

    #[test]
    #[ignore = "needs root, for a network namespace"]
    fn a_router_outside_the_subnet() {
        let routed = std::thread::spawn(|| {
            assert_eq!(unsafe { libc::unshare(libc::CLONE_NEWNET) }, 0, "{}", io::Error::last_os_error());
            let l = leased([10, 1, 2, 3], [255; 4]);
            link_up("lo").unwrap();
            set_addr("lo", libc::SIOCSIFADDR, l.ip).unwrap();
            set_addr("lo", libc::SIOCSIFNETMASK, l.mask).unwrap();
            assert_eq!(address("lo"), Some(l.ip));
            let via = Ipv4Addr::new(10, 1, 9, 1);
            assert!(route("lo", Ipv4Addr::UNSPECIFIED, Ipv4Addr::UNSPECIFIED, via, libc::RTF_GATEWAY).is_err());
            default_route("lo", &l, via).unwrap();
            fs::read_to_string("/proc/thread-self/net/route").unwrap().lines().count()
        });
        // The heading, the router and the default.
        assert_eq!(routed.join().unwrap(), 3);
    }
}
