//! The settings of a WireGuard tunnel, as they are written in its files.

use std::{fmt, net::IpAddr};

/// A key is 32 bytes, which are written with 44 letters.
const KEY_LETTERS: usize = 44;
const IPV4_BITS: u32 = 32;
const IPV6_BITS: u32 = 128;

/// An address with how many of its bits belong to the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address {
    pub ip: IpAddr,
    pub prefix_bits: u32,
}

impl Address {
    /// Reads an address such as `10.7.0.2/24`, which stands alone without the bits.
    pub fn parse(text: &str) -> Option<Self> {
        let (ip, bits) = text
            .trim()
            .split_once('/')
            .map_or((text.trim(), None), |(ip, bits)| (ip, Some(bits)));
        let ip: IpAddr = ip.parse().ok()?;
        let most = if ip.is_ipv4() { IPV4_BITS } else { IPV6_BITS };
        let prefix_bits = match bits {
            None => most,
            Some(bits) => bits.parse().ok().filter(|bits| *bits <= most)?,
        };
        Some(Self { ip, prefix_bits })
    }
}

/// A computer on the other side.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Peer {
    pub public_key: String,
    /// A second key that both sides know, or nothing.
    pub shared_key: String,
    /// A name or address with a port, or nothing when the other side connects.
    pub endpoint: String,
    /// The networks that are reached through it.
    pub allowed: Vec<String>,
    pub keepalive_seconds: u32,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct WireGuard {
    pub name: String,
    pub private_key: String,
    pub addresses: Vec<Address>,
    pub name_servers: Vec<IpAddr>,
    pub search_domains: Vec<String>,
    /// The size of a packet, or 0 for the usual one.
    pub mtu_bytes: u32,
    /// The port others connect to, or 0 for any.
    pub listen_port: u16,
    pub peers: Vec<Peer>,
}

// Requests are written to the log when they fail, where a key must never appear.
impl fmt::Debug for WireGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "WireGuard({})", self.name)
    }
}

/// Returns whether a text has the form of a key.
pub fn is_key(text: &str) -> bool {
    let is_letter = |letter: u8| letter.is_ascii_alphanumeric() || letter == b'+' || letter == b'/';
    let letters = text.strip_suffix('=').unwrap_or_default();
    letters.len() == KEY_LETTERS - 1 && letters.bytes().all(is_letter)
}

/// Splits a list with commas or spaces between its parts.
pub fn parts(text: &str) -> impl Iterator<Item = &str> {
    text.split([',', ' ', '\t']).filter(|part| !part.is_empty())
}

/// Returns whether a text is a name or address with a port.
pub fn is_endpoint(text: &str) -> bool {
    let Some((host, port)) = text.rsplit_once(':') else {
        return false;
    };
    let is_bracketed = host.starts_with('[') && host.ends_with(']');
    let is_host = !host.is_empty() && (is_bracketed || !host.contains(':')) && !host.contains(char::is_whitespace);
    is_host && port.parse::<u16>().is_ok_and(|port| port > 0)
}

impl WireGuard {
    /// Returns whether a text has the parts of such a file.
    pub fn is_file(text: &str) -> bool {
        let has = |wanted: &str| text.lines().any(|line| line.trim().eq_ignore_ascii_case(wanted));
        has("[Interface]") && has("[Peer]")
    }

    /// Reads a file and returns why it cannot be used.
    pub fn parse(name: &str, text: &str) -> Result<Self, &'static str> {
        let mut tunnel = Self {
            name: name.to_owned(),
            ..Self::default()
        };
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.starts_with('[') {
                if line.eq_ignore_ascii_case("[Peer]") {
                    tunnel.peers.push(Peer::default());
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
            match tunnel.peers.last_mut() {
                Some(peer) => read_peer(peer, &key, value)?,
                None => tunnel.read_own(&key, value)?,
            }
        }
        tunnel.problem().map_or(Ok(tunnel), Err)
    }

    fn read_own(&mut self, key: &str, value: &str) -> Result<(), &'static str> {
        match key {
            "privatekey" => value.clone_into(&mut self.private_key),
            "address" => {
                for part in parts(value) {
                    self.addresses
                        .push(Address::parse(part).ok_or("An address in the file is wrong.")?);
                }
            }
            "dns" => self.read_name_servers(value),
            "mtu" => self.mtu_bytes = value.parse().map_err(|_| "The MTU in the file is wrong.")?,
            "listenport" => self.listen_port = value.parse().map_err(|_| "The port in the file is wrong.")?,
            _ => {}
        }
        Ok(())
    }

    /// Takes servers for names, between which domains can stand.
    pub fn read_name_servers(&mut self, text: &str) {
        for part in parts(text) {
            match part.parse() {
                Ok(server) => self.name_servers.push(server),
                Err(_) => self.search_domains.push(part.to_owned()),
            }
        }
    }

    /// Returns what is missing or wrong.
    pub fn problem(&self) -> Option<&'static str> {
        if !is_key(&self.private_key) {
            return Some("The private key has 44 letters and ends with an equals sign.");
        }
        if self.addresses.is_empty() {
            return Some("The address of this computer in the tunnel is missing.");
        }
        if self.peers.is_empty() {
            return Some("The server is missing.");
        }
        self.peers.iter().find_map(Peer::problem)
    }

    /// Returns whether everything goes through the tunnel.
    pub fn takes_all(&self) -> bool {
        let is_everything = |network: &String| Address::parse(network).is_some_and(|address| address.prefix_bits == 0);
        self.peers.iter().flat_map(|peer| &peer.allowed).any(is_everything)
    }

    /// Lists the domains whose names the servers of the tunnel know.
    pub fn name_server_domains(&self) -> Vec<String> {
        /// Stands for all names, so that none is asked for outside of the tunnel.
        const ALL_NAMES: &str = "~";
        let mut domains = self.search_domains.clone();
        if self.takes_all() {
            domains.push(ALL_NAMES.to_owned());
        }
        domains
    }
}

fn read_peer(peer: &mut Peer, key: &str, value: &str) -> Result<(), &'static str> {
    const OFF: &str = "off";
    match key {
        "publickey" => value.clone_into(&mut peer.public_key),
        "presharedkey" => value.clone_into(&mut peer.shared_key),
        "endpoint" => value.clone_into(&mut peer.endpoint),
        "allowedips" => peer.allowed.extend(parts(value).map(str::to_owned)),
        "persistentkeepalive" if value != OFF => {
            peer.keepalive_seconds = value.parse().map_err(|_| "The keepalive time in the file is wrong.")?;
        }
        _ => {}
    }
    Ok(())
}

impl Peer {
    fn problem(&self) -> Option<&'static str> {
        if !is_key(&self.public_key) {
            Some("The public key of the server has 44 letters and ends with an equals sign.")
        } else if !self.shared_key.is_empty() && !is_key(&self.shared_key) {
            Some("The shared key has 44 letters and ends with an equals sign.")
        } else if !self.endpoint.is_empty() && !is_endpoint(&self.endpoint) {
            Some("The server is a name or address with a port, such as vpn.example.com:51820.")
        } else if self.allowed.is_empty() || self.allowed.iter().any(|network| Address::parse(network).is_none()) {
            Some("The networks look like 10.7.0.0/24, or 0.0.0.0/0 for everything.")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN_KEY: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
    const OTHER_KEY: &str = "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=";

    fn file(peer: &str) -> String {
        format!(
            "[Interface] \nprivatekey={OWN_KEY}\nAddress = 10.7.0.2/24, fd00:7::2/64 # mine\nDNS = 10.7.0.1, lan\n[Peer]\n{peer}"
        )
    }

    #[test]
    fn a_file_is_read_with_all_its_parts() {
        let text = file(&format!(
            "PublicKey = {OTHER_KEY}\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = [2001:db8::1]:51820\nPersistentKeepalive = 25"
        ));
        assert!(WireGuard::is_file(&text));
        let tunnel = WireGuard::parse("home", &text).expect("the file is complete");
        assert_eq!(tunnel.addresses.len(), 2);
        assert_eq!(
            (tunnel.name_servers.len(), tunnel.search_domains.clone()),
            (1, vec!["lan".to_owned()])
        );
        assert_eq!(tunnel.peers[0].keepalive_seconds, 25);
        assert!(tunnel.takes_all());
        assert_eq!(tunnel.name_server_domains(), ["lan", "~"]);
        assert!(!format!("{tunnel:?}").contains(OWN_KEY));
    }

    #[test]
    fn a_broken_file_says_what_is_wrong() {
        let without_networks = file(&format!("PublicKey = {OTHER_KEY}"));
        assert!(WireGuard::parse("x", &without_networks).is_err_and(|problem| problem.contains("0.0.0.0/0")));
        let wrong_key = file("PublicKey = abc\nAllowedIPs = 10.0.0.0/8");
        assert!(WireGuard::parse("x", &wrong_key).is_err_and(|problem| problem.contains("public key")));
        assert!(!WireGuard::is_file("client\ndev tun\nremote vpn.example.com 1194"));
    }

    #[test]
    fn servers_need_a_port() {
        assert!(
            ["vpn.example.com:51820", "192.0.2.1:1", "[2001:db8::1]:51820"]
                .into_iter()
                .all(is_endpoint)
        );
        assert!(
            ![
                "vpn.example.com",
                "2001:db8::1:51820",
                ":51820",
                "a b:1",
                "host:0",
                "host:99999"
            ]
            .into_iter()
            .any(is_endpoint)
        );
    }
}
