//! Native Win32 `iphlpapi` readers for network adapters, routes, interface
//! metrics, and unicast addresses. Avoids spawning PowerShell for routine
//! egress and VPN checks.

#![cfg(target_os = "windows")]

use std::collections::HashMap;
use std::ffi::c_void;
use std::net::Ipv4Addr;

use super::{AdapterInfo, RouteRow};

const AF_INET: u16 = 2;
const NO_ERROR: u32 = 0;
const IF_MAX_STRING_SIZE: usize = 256;
const IF_MAX_PHYS_ADDRESS_LENGTH: usize = 32;
const SCOPE_LEVEL_COUNT: usize = 16;
const IF_OPER_STATUS_UP: i32 = 1;

#[link(name = "iphlpapi")]
extern "system" {
    fn GetIfTable2(table: *mut *mut MibIfTable2) -> u32;
    fn GetIpForwardTable2(family: u16, table: *mut *mut MibIpForwardTable2) -> u32;
    fn GetIpInterfaceTable(family: u16, table: *mut *mut MibIpInterfaceTable) -> u32;
    fn GetUnicastIpAddressTable(family: u16, table: *mut *mut MibUnicastIpAddressTable) -> u32;
    fn FreeMibTable(memory: *mut c_void);
}

struct MibTable<T>(*mut T);

impl<T> MibTable<T> {
    fn is_null(&self) -> bool {
        self.0.is_null()
    }
}

impl<T> Drop for MibTable<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                FreeMibTable(self.0 as *mut c_void);
            }
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SockAddrIn {
    sin_family: u16,
    sin_port: u16,
    sin_addr: [u8; 4],
    sin_zero: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
union SockAddrInet {
    ipv4: SockAddrIn,
    // SOCKADDR_IN6 is 28 bytes with 4-byte alignment (from `sin6_flowinfo: ULONG`).
    // Using `[u32; 7]` enforces both exact size (28) and alignment (4) so
    // `IP_ADDRESS_PREFIX` is 32 bytes and `next_hop` stays at offset 44.
    raw: [u32; 7],
    si_family: u16,
}

const _: () = {
    assert!(std::mem::size_of::<SockAddrInet>() == 28);
    assert!(std::mem::align_of::<SockAddrInet>() == 4);
    assert!(std::mem::size_of::<IpAddressPrefix>() == 32);
    assert!(std::mem::size_of::<MibIpForwardRow2>() == 104);
    assert!(std::mem::size_of::<MibIfRow2>() == 1352);
    assert!(std::mem::size_of::<MibIpInterfaceRow>() == 168);
    assert!(std::mem::size_of::<MibUnicastIpAddressRow>() == 80);
};

impl SockAddrInet {
    fn ipv4_addr(&self) -> Option<Ipv4Addr> {
        unsafe {
            if self.si_family == AF_INET {
                Some(Ipv4Addr::from(self.ipv4.sin_addr))
            } else {
                None
            }
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct IpAddressPrefix {
    prefix: SockAddrInet,
    prefix_length: u8,
}

#[repr(C)]
struct MibIpForwardRow2 {
    interface_luid: u64,
    interface_index: u32,
    destination_prefix: IpAddressPrefix,
    next_hop: SockAddrInet,
    site_prefix_length: u8,
    valid_lifetime: u32,
    preferred_lifetime: u32,
    metric: u32,
    protocol: i32,
    loopback: u8,
    autoconfigure_address: u8,
    publish: u8,
    immortal: u8,
    age: u32,
    origin: i32,
}

#[repr(C)]
struct MibIpForwardTable2 {
    num_entries: u32,
    // Natural alignment of MibIpForwardRow2 is 8 (interface_luid: u64).
    table: [MibIpForwardRow2; 1],
}

#[repr(C)]
struct MibIfRow2 {
    interface_luid: u64,
    interface_index: u32,
    interface_guid: [u8; 16],
    alias: [u16; IF_MAX_STRING_SIZE + 1],
    description: [u16; IF_MAX_STRING_SIZE + 1],
    physical_address_length: u32,
    physical_address: [u8; IF_MAX_PHYS_ADDRESS_LENGTH],
    permanent_physical_address: [u8; IF_MAX_PHYS_ADDRESS_LENGTH],
    mtu: u32,
    if_type: u32,
    tunnel_type: i32,
    media_type: i32,
    physical_media_type: i32,
    access_type: i32,
    direction_type: i32,
    interface_and_oper_status_flags: u8,
    oper_status: i32,
    admin_status: i32,
    media_connect_state: i32,
    network_guid: [u8; 16],
    connection_type: i32,
    transmit_link_speed: u64,
    receive_link_speed: u64,
    // 9 In* counters + 8 Out* counters + OutQLen = 18 u64 fields in MIB_IF_ROW2.
    counters: [u64; 18],
}

#[repr(C)]
struct MibIfTable2 {
    num_entries: u32,
    table: [MibIfRow2; 1],
}

#[repr(C)]
struct MibIpInterfaceRow {
    family: u16,
    interface_luid: u64,
    interface_index: u32,
    max_reassembly_size: u32,
    interface_identifier: u64,
    min_router_adv_interval: u32,
    max_router_adv_interval: u32,
    advertising_enabled: u8,
    forwarding_enabled: u8,
    weak_host_send: u8,
    weak_host_receive: u8,
    use_automatic_metric: u8,
    use_nud: u8,
    managed_address_config: u8,
    other_stateful_config: u8,
    advertise_default_route: u8,
    router_discovery_behavior: i32,
    dad_transmits: u32,
    base_reachable_time: u32,
    retransmit_time: u32,
    path_mtu_discovery_timeout: u32,
    link_local_address_behavior: i32,
    link_local_address_timeout: u32,
    zone_indices: [u32; SCOPE_LEVEL_COUNT],
    site_prefix_length: u32,
    metric: u32,
    nl_mtu: u32,
    connected: u8,
    supports_wake_up_patterns: u8,
    supports_neighbor_discovery: u8,
    supports_router_discovery: u8,
    reachable_time: u32,
    transmit_offload: u8,
    receive_offload: u8,
    disable_default_routes: u8,
}

#[repr(C)]
struct MibIpInterfaceTable {
    num_entries: u32,
    table: [MibIpInterfaceRow; 1],
}

#[repr(C)]
struct MibUnicastIpAddressRow {
    address: SockAddrInet,
    interface_luid: u64,
    interface_index: u32,
    prefix_origin: i32,
    suffix_origin: i32,
    valid_lifetime: u32,
    preferred_lifetime: u32,
    on_link_prefix_length: u8,
    skip_as_source: u8,
    dad_state: i32,
    scope_id: u32,
    creation_timestamp: i64,
}

#[repr(C)]
struct MibUnicastIpAddressTable {
    num_entries: u32,
    table: [MibUnicastIpAddressRow; 1],
}

fn wide_nul_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

pub(super) fn list_adapters() -> Option<Vec<AdapterInfo>> {
    let mut ptr: *mut MibIfTable2 = std::ptr::null_mut();
    let rc = unsafe { GetIfTable2(&mut ptr) };
    if rc != NO_ERROR || ptr.is_null() {
        return None;
    }
    let table = MibTable(ptr);
    if table.is_null() {
        return None;
    }
    unsafe {
        let count = (*table.0).num_entries as usize;
        let base = (*table.0).table.as_ptr();
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let row = &*base.add(i);
            let hardware = (row.interface_and_oper_status_flags & 0x01) != 0;
            out.push(AdapterInfo {
                if_index: row.interface_index,
                if_type: row.if_type,
                hardware,
                up: row.oper_status == IF_OPER_STATUS_UP,
                name: wide_nul_to_string(&row.alias),
                description: wide_nul_to_string(&row.description),
            });
        }
        Some(out)
    }
}

pub(super) fn list_routes_v4() -> Option<Vec<RouteRow>> {
    let mut ptr: *mut MibIpForwardTable2 = std::ptr::null_mut();
    let rc = unsafe { GetIpForwardTable2(AF_INET, &mut ptr) };
    if rc != NO_ERROR || ptr.is_null() {
        return None;
    }
    let table = MibTable(ptr);
    unsafe {
        let count = (*table.0).num_entries as usize;
        let base = (*table.0).table.as_ptr();
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let row = &*base.add(i);
            let Some(dst_ip) = row.destination_prefix.prefix.ipv4_addr() else {
                continue;
            };
            let next_hop = row
                .next_hop
                .ipv4_addr()
                .unwrap_or_else(|| Ipv4Addr::new(0, 0, 0, 0));
            out.push(RouteRow {
                if_index: row.interface_index,
                dst_ip,
                prefix_len: row.destination_prefix.prefix_length,
                next_hop,
                metric: row.metric,
            });
        }
        Some(out)
    }
}

pub(super) fn list_interface_metrics_v4() -> HashMap<u32, u32> {
    let mut ptr: *mut MibIpInterfaceTable = std::ptr::null_mut();
    let rc = unsafe { GetIpInterfaceTable(AF_INET, &mut ptr) };
    if rc != NO_ERROR || ptr.is_null() {
        return HashMap::new();
    }
    let table = MibTable(ptr);
    unsafe {
        let count = (*table.0).num_entries as usize;
        let base = (*table.0).table.as_ptr();
        let mut out = HashMap::with_capacity(count);
        for i in 0..count {
            let row = &*base.add(i);
            out.insert(row.interface_index, row.metric);
        }
        out
    }
}

pub(super) fn list_ipv4_interface_map() -> HashMap<Ipv4Addr, u32> {
    let mut ptr: *mut MibUnicastIpAddressTable = std::ptr::null_mut();
    let rc = unsafe { GetUnicastIpAddressTable(AF_INET, &mut ptr) };
    if rc != NO_ERROR || ptr.is_null() {
        return HashMap::new();
    }
    let table = MibTable(ptr);
    unsafe {
        let count = (*table.0).num_entries as usize;
        let base = (*table.0).table.as_ptr();
        let mut out = HashMap::with_capacity(count);
        for i in 0..count {
            let row = &*base.add(i);
            if let Some(ip) = row.address.ipv4_addr() {
                out.insert(ip, row.interface_index);
            }
        }
        out
    }
}
