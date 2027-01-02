//! The local request boundary: the daemon only ever listens on this computer.
//!
//! Host and Origin checks on every request live in [`crate::routes::evaluate_origin_request`];
//! this module guards the address the daemon binds before any socket is opened.

use std::net::{IpAddr, Ipv4Addr};

use crate::DaemonError;

/// Resolves the `--host` value to the loopback address the daemon binds, refusing every other
/// address (`0.0.0.0`, `::`, LAN or public addresses, other host names) before a socket opens.
/// `localhost` binds `127.0.0.1`, so no resolver can turn it into another address.
pub fn loopback_bind_ip(host: &str) -> Result<IpAddr, DaemonError> {
    let trimmed = host.trim();
    if trimmed.eq_ignore_ascii_case("localhost") {
        return Ok(IpAddr::V4(Ipv4Addr::LOCALHOST));
    }
    match trimmed.parse::<IpAddr>() {
        Ok(ip) if ip.is_loopback() => Ok(ip),
        Ok(_) | Err(_) => Err(DaemonError::NonLoopbackBind(host.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_hosts_are_bindable() {
        for (host, allowed) in [
            ("127.0.0.1", true),
            ("127.0.0.2", true),
            ("::1", true),
            ("localhost", true),
            ("LocalHost", true),
            ("0.0.0.0", false),
            ("::", false),
            ("192.168.1.20", false),
            ("10.0.0.1", false),
            ("example.com", false),
            ("[::1]", false),
            ("", false),
        ] {
            assert_eq!(loopback_bind_ip(host).is_ok(), allowed, "host {host:?}");
        }
    }
}
