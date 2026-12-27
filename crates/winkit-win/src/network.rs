//! Liệt kê địa chỉ LAN và xếp hạng để chọn mặc định hợp lý.

use std::net::Ipv4Addr;

use windows::Win32::Foundation::{
    ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, ERROR_SUCCESS, WIN32_ERROR,
};
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_GATEWAYS, GetAdaptersAddresses, IF_TYPE_PPP, IF_TYPE_TUNNEL,
    IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{
    AF_INET, IpDadStatePreferred, SOCKADDR_IN, SOCKET_ADDRESS,
};
use windows::core::PWSTR;

use crate::WinBridgeError;

/// Loại card mạng, xếp theo thứ tự ưu tiên giảm dần.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AdapterKind {
    /// Điểm phát sóng di động của Windows đang bật.
    MobileHotspot,
    /// Card vật lý hoặc Hyper-V External Switch có default gateway.
    LanWithGateway,
    /// Card vật lý đang bật nhưng không có default gateway.
    LanNoGateway,
    /// WSL, Hyper-V nội bộ, VPN, Tailscale, WireGuard, Docker...
    VirtualOrTunnel,
    /// Địa chỉ tự cấp `169.254.x.x`; không bao giờ nên chọn mặc định.
    LinkLocalOnly,
}

/// Một địa chỉ IPv4 trên card mạng đang hoạt động.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanInterface {
    pub if_index: u32,
    pub name: String,
    pub description: String,
    pub ipv4: Ipv4Addr,
    pub prefix_len: u8,
    pub metric: u32,
    pub has_default_gateway: bool,
    pub kind: AdapterKind,
}

const VIRTUAL_KEYWORDS: &[&str] = &[
    "wsl",
    "tailscale",
    "wireguard",
    "tap-windows",
    "wintun",
    "zerotier",
    "vmware",
    "virtualbox",
    "docker",
    "radmin",
    "bluetooth",
];

fn classify(
    name: &str,
    description: &str,
    if_type: u32,
    ipv4: Ipv4Addr,
    has_gateway: bool,
) -> AdapterKind {
    let name = name.to_lowercase();
    let description = description.to_lowercase();
    if ipv4.is_link_local() {
        return AdapterKind::LinkLocalOnly;
    }
    // Phải xét trước danh sách từ khóa: tên card của Mobile Hotspot cũng có chữ "Virtual".
    if description.contains("microsoft wi-fi direct virtual adapter") {
        return AdapterKind::MobileHotspot;
    }
    // Kết nối VPN có sẵn của Windows hiện ra dưới dạng PPP.
    if matches!(if_type, IF_TYPE_TUNNEL | IF_TYPE_PPP)
        || VIRTUAL_KEYWORDS
            .iter()
            .any(|word| name.contains(word) || description.contains(word))
    {
        return AdapterKind::VirtualOrTunnel;
    }
    let is_hyper_v =
        name.contains("vethernet") || description.contains("hyper-v virtual ethernet adapter");
    match (has_gateway, is_hyper_v) {
        (true, _) => AdapterKind::LanWithGateway,
        (false, true) => AdapterKind::VirtualOrTunnel,
        (false, false) => AdapterKind::LanNoGateway,
    }
}

fn is_usable(ip: Ipv4Addr) -> bool {
    !(ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast())
}

fn sort_by_preference(interfaces: &mut [LanInterface]) {
    interfaces.sort_by_key(|i| (i.kind, i.metric, i.if_index));
}

/// Liệt kê địa chỉ IPv4 dùng được, địa chỉ nên chọn mặc định đứng đầu.
pub fn list_lan_interfaces() -> Result<Vec<LanInterface>, WinBridgeError> {
    let buffer = query_adapters()?;
    let mut interfaces = Vec::new();
    if !buffer.is_empty() {
        let mut next = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !next.is_null() {
            // SAFETY: danh sách do GetAdaptersAddresses ghi vào `buffer`; `buffer` còn sống, căn 8 byte
            // và mọi con trỏ bên trong trỏ vào chính nó.
            let adapter = unsafe { &*next };
            collect(adapter, &mut interfaces);
            next = adapter.Next;
        }
    }
    sort_by_preference(&mut interfaces);
    Ok(interfaces)
}

/// Vùng đệm `u64` để bảo đảm căn 8 byte cho `IP_ADAPTER_ADDRESSES_LH`. Rỗng nếu không có card nào.
fn query_adapters() -> Result<Vec<u64>, WinBridgeError> {
    let mut size: u32 = 16 * 1024;
    let mut status = ERROR_BUFFER_OVERFLOW;
    // Danh sách card có thể dài ra giữa hai lần gọi nên phải thử lại có giới hạn.
    for _ in 0..3 {
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        size = (buffer.len() * 8) as u32;
        // SAFETY: `buffer` có đúng `size` byte ghi được; `size` là biến cục bộ hợp lệ.
        status = WIN32_ERROR(unsafe {
            GetAdaptersAddresses(
                u32::from(AF_INET.0),
                GAA_FLAG_INCLUDE_GATEWAYS,
                None,
                Some(buffer.as_mut_ptr().cast()),
                &mut size,
            )
        });
        match status {
            ERROR_SUCCESS => return Ok(buffer),
            ERROR_NO_DATA => return Ok(Vec::new()),
            ERROR_BUFFER_OVERFLOW => {}
            _ => break,
        }
    }
    Err(WinBridgeError::from_code(status, "liệt kê card mạng"))
}

fn collect(adapter: &IP_ADAPTER_ADDRESSES_LH, interfaces: &mut Vec<LanInterface>) {
    if adapter.OperStatus != IfOperStatusUp {
        return;
    }
    // SAFETY: các chuỗi nằm trong vùng đệm của GetAdaptersAddresses và kết thúc bằng NUL.
    let (name, description) = unsafe {
        (
            read_text(adapter.FriendlyName),
            read_text(adapter.Description),
        )
    };

    let mut has_gateway = false;
    let mut gateway = adapter.FirstGatewayAddress;
    while !gateway.is_null() {
        // SAFETY: phần tử của danh sách liên kết trong cùng vùng đệm còn sống.
        let entry = unsafe { &*gateway };
        // SAFETY: địa chỉ do hệ thống ghi vào cùng vùng đệm.
        has_gateway |= unsafe { read_ipv4(&entry.Address) }.is_some_and(|ip| !ip.is_unspecified());
        gateway = entry.Next;
    }

    // SAFETY: trường IfIndex của union luôn được GetAdaptersAddresses điền.
    let if_index = unsafe { adapter.Anonymous1.Anonymous.IfIndex };
    let mut unicast = adapter.FirstUnicastAddress;
    while !unicast.is_null() {
        // SAFETY: phần tử của danh sách liên kết trong cùng vùng đệm còn sống.
        let entry = unsafe { &*unicast };
        unicast = entry.Next;
        if entry.DadState != IpDadStatePreferred {
            continue;
        }
        // SAFETY: địa chỉ do hệ thống ghi vào cùng vùng đệm.
        let Some(ipv4) = unsafe { read_ipv4(&entry.Address) }.filter(|ip| is_usable(*ip)) else {
            continue;
        };
        interfaces.push(LanInterface {
            if_index,
            kind: classify(&name, &description, adapter.IfType, ipv4, has_gateway),
            name: name.clone(),
            description: description.clone(),
            ipv4,
            prefix_len: entry.OnLinkPrefixLength,
            metric: adapter.Ipv4Metric,
            has_default_gateway: has_gateway,
        });
    }
}

/// # Safety
/// `text` phải là null hoặc trỏ tới chuỗi UTF-16 kết thúc bằng NUL còn sống.
unsafe fn read_text(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: theo điều kiện của hàm.
    String::from_utf16_lossy(unsafe { text.as_wide() })
}

/// # Safety
/// `address.lpSockaddr` phải là null hoặc trỏ tới `iSockaddrLength` byte còn sống.
unsafe fn read_ipv4(address: &SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    if address.lpSockaddr.is_null()
        || usize::try_from(address.iSockaddrLength).ok()? < size_of::<SOCKADDR_IN>()
    {
        return None;
    }
    // SAFETY: đủ độ dài cho SOCKADDR_IN; đọc không cần căn lề.
    let socket = unsafe { address.lpSockaddr.cast::<SOCKADDR_IN>().read_unaligned() };
    if socket.sin_family != AF_INET {
        return None;
    }
    // SAFETY: mọi biến thể của union S_un đều là 4 byte số nguyên.
    let network_order = unsafe { socket.sin_addr.S_un.S_addr };
    Some(Ipv4Addr::from(u32::from_be(network_order)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::NetworkManagement::IpHelper::{IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211};

    const LAN: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 20);

    fn kind(name: &str, description: &str, if_type: u32, gateway: bool) -> AdapterKind {
        classify(name, description, if_type, LAN, gateway)
    }

    #[test]
    fn mobile_hotspot_wins_over_virtual_keywords() {
        for description in [
            "Microsoft Wi-Fi Direct Virtual Adapter",
            "Microsoft Wi-Fi Direct Virtual Adapter #2",
        ] {
            for name in ["Local Area Connection* 10", "Docker hotspot"] {
                let got = kind(name, description, IF_TYPE_IEEE80211, false);
                assert_eq!(got, AdapterKind::MobileHotspot);
            }
        }
    }

    #[test]
    fn hyper_v_depends_on_gateway() {
        let eth = IF_TYPE_ETHERNET_CSMACD;
        let hyper_v = "Hyper-V Virtual Ethernet Adapter";
        let with = |name, gateway| kind(name, hyper_v, eth, gateway);
        assert_eq!(
            with("vEthernet (External)", true),
            AdapterKind::LanWithGateway
        );
        assert_eq!(
            with("vEthernet (Default Switch)", false),
            AdapterKind::VirtualOrTunnel
        );
        assert_eq!(with("Tên đã đổi", false), AdapterKind::VirtualOrTunnel);
        // WSL là mạng ảo kể cả khi có gateway.
        assert_eq!(
            with("vEthernet (WSL (Hyper-V firewall))", true),
            AdapterKind::VirtualOrTunnel
        );
    }

    #[test]
    fn physical_adapters_split_by_gateway() {
        let wifi = "Intel(R) Wi-Fi 6 AX201 160MHz";
        let ethernet = "Realtek PCIe GbE Family Controller";
        assert_eq!(
            kind("Wi-Fi", wifi, IF_TYPE_IEEE80211, true),
            AdapterKind::LanWithGateway
        );
        assert_eq!(
            kind("Ethernet", ethernet, IF_TYPE_ETHERNET_CSMACD, false),
            AdapterKind::LanNoGateway
        );
    }

    #[test]
    fn vpn_and_tunnels_are_virtual_even_with_gateway() {
        let eth = IF_TYPE_ETHERNET_CSMACD;
        for (name, description, if_type) in [
            ("Tailscale", "Tailscale Tunnel", 53),
            ("wg0", "WireGuard Tunnel", 53),
            ("OpenVPN", "TAP-Windows Adapter V9", eth),
            ("OpenVPN Wintun", "Wintun Userspace Tunnel", 53),
            ("ZeroTier One", "ZeroTier Virtual Port", eth),
            ("VMnet8", "VMware Virtual Ethernet Adapter for VMnet8", eth),
            ("Ethernet 3", "VirtualBox Host-Only Ethernet Adapter", eth),
            ("Radmin VPN", "Famatech Radmin VPN Ethernet Adapter", eth),
            (
                "Bluetooth Network Connection",
                "Bluetooth Device (PAN)",
                eth,
            ),
            ("Công ty", "WAN Miniport (IKEv2)", IF_TYPE_PPP),
            ("Teredo", "Tunneling interface", IF_TYPE_TUNNEL),
        ] {
            assert_eq!(
                kind(name, description, if_type, true),
                AdapterKind::VirtualOrTunnel,
                "{name}"
            );
        }
    }

    #[test]
    fn link_local_is_checked_first() {
        let apipa = Ipv4Addr::new(169, 254, 3, 4);
        let hotspot = "Microsoft Wi-Fi Direct Virtual Adapter";
        let got = classify("x", hotspot, IF_TYPE_IEEE80211, apipa, true);
        assert_eq!(got, AdapterKind::LinkLocalOnly);
    }

    #[test]
    fn unusable_addresses_are_filtered() {
        for ip in [
            "127.0.0.1",
            "127.8.8.8",
            "0.0.0.0",
            "224.0.0.251",
            "255.255.255.255",
        ] {
            assert!(!is_usable(ip.parse().unwrap()), "{ip}");
        }
        assert!(is_usable(LAN));
    }

    #[test]
    fn sorted_by_kind_then_metric_then_index() {
        let item = |kind, metric, if_index| LanInterface {
            if_index,
            name: String::new(),
            description: String::new(),
            ipv4: LAN,
            prefix_len: 24,
            metric,
            has_default_gateway: false,
            kind,
        };
        let mut list = [
            item(AdapterKind::LinkLocalOnly, 1, 1),
            item(AdapterKind::VirtualOrTunnel, 1, 2),
            item(AdapterKind::LanWithGateway, 50, 3),
            item(AdapterKind::LanWithGateway, 25, 9),
            item(AdapterKind::LanWithGateway, 25, 4),
            item(AdapterKind::MobileHotspot, 90, 5),
            item(AdapterKind::LanNoGateway, 1, 6),
        ];
        sort_by_preference(&mut list);
        assert_eq!(list.map(|i| i.if_index), [5, 4, 9, 3, 6, 2, 1]);
    }
}
