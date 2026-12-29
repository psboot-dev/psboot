//! A USB game pad's held button, for the hidden menu: the firmware makes no console input of a pad. Reads through
//! EFI_USB_IO_PROTOCOL, and only where no driver of the firmware's has the interface.
use crate::efi;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr::null_mut;
use uefi_raw::protocol::usb::io::UsbIoProtocol;
use uefi_raw::protocol::usb::{
    ConfigDescriptor, DataDirection, DeviceDescriptor, DeviceRequest, EndpointDescriptor, InterfaceDescriptor,
    UsbTransferStatus,
};
use uefi_raw::table::boot::{BootServices, EventType, TimerDelay, Tpl};
use uefi_raw::{Handle, Status};

/// No further interface is asked after this, in the firmware's 100 ns.
const LOOK: u64 = 600_000;
/// Milliseconds for one transfer; 0 would be for ever. A pad's interrupt endpoint is polled every 10 ms or sooner.
const CONTROL: u32 = 20;
const INTERRUPT: usize = 16;
/// The first report may have waited in the pad since the firmware set it up.
const REPORTS: usize = 3;
/// The longest report, and report descriptor, read.
const REPORT_MAX: usize = 1024;
const DESCRIPTOR_MAX: u16 = 4096;
/// Vendors whose joysticks and adapters Linux never asks for a report (HID_QUIRK_NOGET): CH Products, WiseGroup.
const NO_GET: [u16; 2] = [0x068e, 0x6677];

/// Whether a pad has a button down.
pub unsafe fn held(bs: &BootServices) -> bool {
    unsafe { any(bs, true) }
}

/// Whether there is a pad.
#[cfg_attr(not(target_os = "uefi"), allow(dead_code))]
pub unsafe fn there(bs: &BootServices) -> bool {
    unsafe { any(bs, false) }
}

/// Whether there is a pad, with `down` one that has a button down.
unsafe fn any(bs: &BootServices, down: bool) -> bool {
    let pads = efi::Handles::new(bs, Some(&UsbIoProtocol::GUID));
    if pads.iter().next().is_none() {
        return false;
    }
    let mut timer = null_mut();
    if unsafe { (bs.create_event)(EventType::TIMER, Tpl::APPLICATION, None, null_mut(), &mut timer) } != Status::SUCCESS
    {
        return false;
    }
    let mut held = false;
    if unsafe { (bs.set_timer)(timer, TimerDelay::RELATIVE, LOOK) } == Status::SUCCESS {
        for h in pads.iter() {
            // The firmware takes unplugged devices away, and starts drivers, at this level: not in between.
            let was = unsafe { (bs.raise_tpl)(Tpl::CALLBACK) };
            held = unsafe { one(bs, h, down) }.unwrap_or(false);
            unsafe { (bs.restore_tpl)(was) };
            if held || unsafe { (bs.check_event)(timer) } == Status::SUCCESS {
                break;
            }
        }
    }
    let _ = unsafe { (bs.close_event)(timer) };
    held
}

/// Whether a driver has `h`'s USB interface, or nobody can say.
unsafe fn taken(bs: &BootServices, h: Handle) -> bool {
    const BY_DRIVER: u32 = 0x10;
    const EXCLUSIVE: u32 = 0x20;
    let (mut list, mut n) = (null_mut(), 0);
    if unsafe { (bs.open_protocol_information)(h, &UsbIoProtocol::GUID, &mut list, &mut n) } != Status::SUCCESS {
        return true;
    }
    if list.is_null() {
        return false;
    }
    let taken = (0..n).any(|i| unsafe { (*list.add(i)).attributes } & (BY_DRIVER | EXCLUSIVE) != 0);
    let _ = unsafe { (bs.free_pool)(list.cast()) };
    taken
}

unsafe fn one(bs: &BootServices, h: Handle, down: bool) -> Option<bool> {
    let io = unsafe { efi::protocol::<UsbIoProtocol>(bs, h, &UsbIoProtocol::GUID) }?;
    let mut i = InterfaceDescriptor {
        length: 0,
        descriptor_type: 0,
        interface_number: 0,
        alternate_setting: 0,
        num_endpoints: 0,
        interface_class: 0,
        interface_subclass: 0,
        interface_protocol: 0,
        interface: 0,
    };
    efi::ok(unsafe { ((*io).get_interface_descriptor)(io, &mut i) }).ok()?;
    let xinput = match (i.interface_class, i.interface_subclass, i.interface_protocol) {
        // A HID device without the boot protocol, which keyboards and mice have.
        (3, 0, _) => false,
        // An Xbox 360 pad with its cable.
        (0xff, 0x5d, 1) => true,
        _ => return None,
    };
    if unsafe { taken(bs, h) } {
        return None;
    }
    let (endpoint, packet) = unsafe { interrupt_in(io, i.num_endpoints) }?;
    let dev = Dev { io, interface: i.interface_number.into(), endpoint, packet };
    if xinput && !down {
        return Some(true);
    }
    if xinput {
        // What it answers on the control pipe is what it can do, every button set, not what is held.
        return unsafe { dev.last(20, xinput_down) }.0;
    }
    // Not the HID descriptor on its own, which some devices do not give. Without its last byte: EDK2's xHCI driver takes
    // a whole one for the bus driver's, and starts its record of the interfaces' settings anew.
    let mut total = [0u8; size_of::<ConfigDescriptor>()];
    efi::ok(unsafe { ((*io).get_config_descriptor)(io, total.as_mut_ptr().cast()) }).ok()?;
    let config = unsafe { dev.control(0x80, 6, 0x200, 0, efi::le16(&total, 2)?.checked_sub(1)?) }?;
    let len = report_descriptor(&config, i.interface_number, i.alternate_setting)?;
    let layout = Layout::parse(&unsafe { dev.control(0x81, 6, 0x2200, dev.interface, len) }?)?;
    if !down {
        return Some(true);
    }
    let (last, silent) = unsafe { dev.last(layout.longest(), |r| layout.down(r)) };
    if !silent || NO_GET.contains(&unsafe { vendor(io) }?) {
        return last;
    }
    // Held since before the last report: by default a pad says only what changes.
    let id = layout.buttons[0].0;
    let now = unsafe { dev.control(0xa1, 1, 0x100 | u16::from(id), dev.interface, layout.len(id) as u16) };
    now.and_then(|r| layout.down(&r)).or(last)
}

unsafe fn vendor(io: *mut UsbIoProtocol) -> Option<u16> {
    let mut d = [0u8; size_of::<DeviceDescriptor>()];
    efi::ok(unsafe { ((*io).get_device_descriptor)(io, d.as_mut_ptr().cast()) }).ok()?;
    efi::le16(&d, 8)
}

/// The first interrupt endpoint of `n` that the device sends on, and its packets' size.
unsafe fn interrupt_in(io: *mut UsbIoProtocol, n: u8) -> Option<(u8, usize)> {
    (0..n.min(16)).find_map(|k| {
        let mut e = EndpointDescriptor {
            length: 0,
            descriptor_type: 0,
            endpoint_address: 0,
            attributes: 0,
            max_packet_size: 0,
            interval: 0,
        };
        efi::ok(unsafe { ((*io).get_endpoint_descriptor)(io, k, &mut e) }).ok()?;
        let packet = usize::from(e.max_packet_size & 0x7ff);
        (e.endpoint_address & 0x80 != 0 && e.attributes & 3 == 3 && packet != 0).then_some((e.endpoint_address, packet))
    })
}

/// The length of the report descriptor of `interface`, in the setting `alternate`, as the `config`uration tells it.
fn report_descriptor(mut config: &[u8], interface: u8, alternate: u8) -> Option<u16> {
    let mut here = false;
    while let [n, kind, ..] = *config {
        let d = config.get(..n.into()).filter(|_| n >= 2)?;
        match kind {
            4 => here = d.get(2..4)? == [interface, alternate],
            0x21 if here && *d.get(6)? == 0x22 => {
                return efi::le16(d, 7).filter(|n| (1..=DESCRIPTOR_MAX).contains(n));
            }
            _ => {}
        }
        config = &config[n.into()..];
    }
    None
}

struct Dev {
    io: *mut UsbIoProtocol,
    interface: u16,
    endpoint: u8,
    packet: usize,
}

impl Dev {
    /// `length` bytes the device answers with.
    unsafe fn control(&self, request_type: u8, request: u8, value: u16, index: u16, length: u16) -> Option<Vec<u8>> {
        let mut b = vec![0u8; length.into()];
        let r = DeviceRequest { request_type, request, value, index, length };
        let mut s = UsbTransferStatus::SUCCESS;
        let (dir, p) = (DataDirection::DATA_IN, b.as_mut_ptr().cast());
        let got = unsafe { ((*self.io).control_transfer)(self.io, &r, dir, CONTROL, p, b.len(), &mut s) };
        (got == Status::SUCCESS && s.is_empty()).then_some(b)
    }

    /// What `down` says of the last of [`REPORTS`] reports of up to `len` bytes that it knows, and whether the device
    /// sent fewer.
    unsafe fn last(&self, len: usize, down: impl Fn(&[u8]) -> Option<bool>) -> (Option<bool>, bool) {
        // Whole packets: a longer one than was asked for would halt the endpoint.
        let mut b = vec![0u8; len.next_multiple_of(self.packet)];
        let mut last = None;
        for _ in 0..REPORTS {
            let (mut n, mut s) = (b.len(), UsbTransferStatus::SUCCESS);
            let p = b.as_mut_ptr().cast();
            let got =
                unsafe { ((*self.io).sync_interrupt_transfer)(self.io, self.endpoint, p, &mut n, INTERRUPT, &mut s) };
            if got != Status::SUCCESS || !s.is_empty() {
                return (last, true);
            }
            last = down(&b[..n.min(b.len())]).or(last);
        }
        (last, false)
    }
}

/// Whether any of `all` buttons is down; every one of many is no hand's doing.
fn some(down: usize, all: usize) -> bool {
    down > 0 && (down < all || all < 4)
}

/// An Xbox 360 pad's report (Linux's xpad.c): the buttons without the d-pad, which psboot's Linux does not count either.
fn xinput_down(r: &[u8]) -> Option<bool> {
    let b = efi::le16(r, 2).filter(|_| r.len() >= 20 && r[..2] == [0, 20])? & 0xf7f0;
    Some(some(b.count_ones() as usize, 11))
}

/// Where a pad's input reports have its buttons, from its report descriptor.
#[derive(Default)]
struct Layout {
    /// The report's ID and the bit in it, after the ID.
    buttons: Vec<(u8, usize)>,
    /// Each input report's ID and bits.
    reports: Vec<(u8, usize)>,
}

impl Layout {
    /// The buttons 1 to 16 of a Joystick or a Game Pad: those Linux gives a pad's codes, and psboot's Linux counts.
    fn parse(mut d: &[u8]) -> Option<Layout> {
        #[derive(Clone, Copy, Default)]
        struct Global {
            page: u32,
            size: u32,
            count: u32,
            id: u8,
        }
        let (mut l, mut g, mut stack) = (Layout::default(), Global::default(), vec![]);
        let (mut usages, mut min) = (Vec::new(), None);
        // How deep the collections go, and whether the outermost is a pad's.
        let (mut depth, mut pad) = (0u32, false);
        while let [head, rest @ ..] = d {
            if *head == 0xfe {
                d = rest.get(2 + usize::from(*rest.first()?)..)?;
                continue;
            }
            let n = [0, 1, 2, 4][usize::from(head & 3)];
            let v = rest.get(..n)?.iter().rev().fold(0, |v, &b| v << 8 | u32::from(b));
            d = &rest[n..];
            // A usage of four bytes brings its page.
            let usage = if n == 4 { v } else { g.page << 16 | v };
            match head & 0xfc {
                0x04 => g.page = v & 0xffff,
                0x74 => g.size = v,
                0x84 => g.id = v as u8,
                0x94 => g.count = v,
                0xa4 if stack.len() < 16 => stack.push(g),
                0xb4 => g = stack.pop()?,
                0x08 if usages.len() < 256 => usages.push(usage),
                0x18 => min = Some(usage),
                0x80 => {
                    let bits = u64::from(g.size) * u64::from(g.count);
                    let at = match l.reports.iter().position(|r| r.0 == g.id) {
                        Some(i) => i,
                        None => {
                            l.reports.push((g.id, 0));
                            l.reports.len() - 1
                        }
                    };
                    let start = l.reports[at].1;
                    if bits > (REPORT_MAX * 8 - start) as u64 {
                        return None;
                    }
                    l.reports[at].1 += bits as usize;
                    // Variables, not padding.
                    if pad && v & 3 == 2 && g.size == 1 {
                        let named = |i: u32| usages.get(i as usize).copied().or(min?.checked_add(i));
                        let button = |i: &u32| matches!(named(*i), Some(0x9_0001..=0x9_0010));
                        l.buttons.extend((0..g.count).filter(button).map(|i| (g.id, start + i as usize)));
                    }
                }
                0xa0 => {
                    if depth == 0 {
                        pad = v == 1 && matches!(usages.last(), Some(0x1_0004 | 0x1_0005));
                    }
                    depth += 1;
                }
                0xc0 => depth = depth.checked_sub(1)?,
                _ => {}
            }
            // A main item ends what was said for it alone.
            if head & 0x0c == 0 {
                usages.clear();
                min = None;
            }
        }
        (!l.buttons.is_empty()).then_some(l)
    }

    /// Bytes of the report `id`, its ID with them.
    fn len(&self, id: u8) -> usize {
        let bits = self.reports.iter().find(|r| r.0 == id).map_or(0, |r| r.1);
        bits.div_ceil(8) + usize::from(id != 0)
    }

    fn longest(&self) -> usize {
        self.reports.iter().map(|r| self.len(r.0)).max().unwrap_or(0)
    }

    /// Whether a button is down in `report`; none for one without buttons.
    fn down(&self, report: &[u8]) -> Option<bool> {
        let (id, data) = match self.buttons.first()?.0 {
            0 => (0, report),
            _ => (*report.first()?, &report[1..]),
        };
        let bits = || self.buttons.iter().filter(|b| b.0 == id).map(|b| b.1);
        let mut down = 0;
        for b in bits() {
            down += usize::from(data.get(b / 8)? >> (b % 8) & 1);
        }
        let all = bits().count();
        (all > 0).then(|| some(down, all))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cheap pad: five axes, a hat, 12 buttons.
    const PLAIN: &[u8] = &[
        0x05, 0x01, 0x09, 0x04, 0xa1, 0x01, 0xa1, 0x02, 0x75, 0x08, 0x95, 0x05, 0x15, 0x00, 0x26, 0xff, 0x00, 0x09,
        0x30, 0x09, 0x31, 0x81, 0x02, 0x75, 0x04, 0x95, 0x01, 0x09, 0x39, 0x81, 0x42, 0x75, 0x01, 0x95, 0x0c, 0x05,
        0x09, 0x19, 0x01, 0x29, 0x0c, 0x81, 0x02, 0x06, 0x00, 0xff, 0x75, 0x01, 0x95, 0x08, 0x09, 0x01, 0x81, 0x02,
        0xc0, 0xa1, 0x02, 0x75, 0x08, 0x95, 0x04, 0x09, 0x02, 0x91, 0x02, 0xc0, 0xc0,
    ];

    #[test]
    fn a_pads_buttons() {
        let l = Layout::parse(PLAIN).unwrap();
        assert_eq!((l.buttons.len(), l.buttons[0], l.longest()), (12, (0, 44), 8));
        let mut r = [0x80, 0x80, 0x80, 0x80, 0x80, 0x0f, 0, 0];
        assert_eq!(l.down(&r), Some(false), "the hat and the axes are no buttons");
        r[7] = 0xff;
        assert_eq!(l.down(&r), Some(false), "nor are the vendor's bits");
        r[5] = 0x1f;
        assert_eq!(l.down(&r), Some(true));
        assert_eq!(l.down(&[0xff; 8]), Some(false), "all at once");
        assert_eq!(l.down(&r[..5]), None);
    }

    #[test]
    fn reports_with_ids_and_many_buttons() {
        let d = [
            0x05, 0x01, 0x09, 0x05, 0xa1, 0x01, 0x85, 0x01, 0xa4, 0x05, 0x09, 0x19, 0x01, 0x29, 0x18, 0x75, 0x01, 0x95,
            0x18, 0x81, 0x02, 0xb4, 0x85, 0x02, 0x75, 0x08, 0x95, 0x20, 0x09, 0x30, 0x81, 0x02, 0xc0,
        ];
        let l = Layout::parse(&d).unwrap();
        assert_eq!((l.buttons.len(), l.len(1), l.longest()), (16, 4, 33));
        assert_eq!(l.down(&[1, 0, 1, 0]), Some(true));
        assert_eq!(l.down(&[1, 0, 0, 1]), Some(false), "button 17, as a throttle's switch");
        assert_eq!(l.down(&[2, 1, 1, 1]), None);
        assert_eq!(l.down(&[]), None);
    }

    #[test]
    fn a_configurations_report_descriptor() {
        let c = [
            9, 2, 59, 0, 2, 1, 0, 0x80, 50, 9, 4, 0, 0, 1, 3, 1, 1, 0, 9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0, 7, 5, 0x81,
            3, 8, 0, 10, 9, 4, 1, 0, 1, 3, 0, 0, 0, 9, 0x21, 0x11, 1, 0, 1, 0x22, 0x21, 1, 7, 5, 0x82, 3, 64, 0,
        ];
        assert_eq!((report_descriptor(&c, 0, 0), report_descriptor(&c, 1, 0)), (Some(63), Some(0x121)));
        assert!(report_descriptor(&c, 1, 1).is_none() && report_descriptor(&c, 2, 0).is_none());
        for n in 0..50 {
            assert_eq!(report_descriptor(&c[..n], 1, 0), None);
        }
        assert_eq!(report_descriptor(&[0; 40], 0, 0), None);
    }

    #[test]
    fn no_pad() {
        // A mouse, a pad without buttons, and descriptors cut short or without sense.
        let mouse = [0x05, 1, 0x09, 2, 0xa1, 1, 0x05, 9, 0x19, 1, 0x29, 3, 0x75, 1, 0x95, 3, 0x81, 2, 0xc0];
        assert!(Layout::parse(&mouse).is_none());
        assert!(Layout::parse(&[0x05, 1, 0x09, 5, 0xa1, 1, 0xc0]).is_none());
        assert!(Layout::parse(&[0xc0]).is_none() && Layout::parse(&[0xb4]).is_none() && Layout::parse(&[]).is_none());
        let huge = [0x05, 1, 0x09, 5, 0xa1, 1, 0x77, 255, 255, 255, 255, 0x97, 255, 255, 255, 255, 0x81, 2];
        assert!(Layout::parse(&huge).is_none());
        for n in 0..PLAIN.len() {
            let _ = Layout::parse(&PLAIN[..n]);
            let _ = Layout::parse(&PLAIN[n..]);
        }
    }

    #[test]
    fn an_xbox_360_pad() {
        let r = |a, b| [&[0, 20, a, b][..], &[0; 16]].concat();
        assert_eq!(xinput_down(&r(0, 0)), Some(false));
        assert_eq!(xinput_down(&r(0, 0x10)), Some(true));
        assert_eq!(xinput_down(&r(0x10, 0)), Some(true));
        assert_eq!(xinput_down(&r(1, 0)), Some(false), "the d-pad");
        assert_eq!(xinput_down(&r(0xff, 0xff)), Some(false), "what it can do");
        assert_eq!(xinput_down(&[1, 3, 6]), None);
        assert_eq!(xinput_down(&[]), None);
    }
}
