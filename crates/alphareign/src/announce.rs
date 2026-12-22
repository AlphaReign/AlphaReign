//! Says on the home network that AlphaReign is here (Bonjour, `_alphareign._tcp`), so that the apps
//! list the server instead of asking for its address. In Docker with a bridge network this does not
//! get out of the container. It only says what `GET /api/v1/setup` tells anybody.

use std::net::SocketAddr;

use mdns_sd::{ServiceDaemon, ServiceInfo};

const SERVICE: &str = "_alphareign._tcp.local.";

/// Announces for as long as it lives.
pub struct Announcer {
    daemon: ServiceDaemon,
    name: String,
}

fn info(name: &str, server_id: &str, version: &str, addr: SocketAddr) -> mdns_sd::Result<ServiceInfo> {
    // A name in one label of at most 63 bytes; two servers of one name differ by their id.
    let mut label: String = name.chars().filter(|c| !c.is_control()).collect();
    while label.len() > 50 {
        label.pop();
    }
    let label = if label.trim().is_empty() { "AlphaReign".to_string() } else { label.trim().to_string() };
    let short = server_id.get(..8).unwrap_or(server_id);
    let host = format!("alphareign-{short}.local.");
    let more = [("id", server_id), ("version", version), ("https", "0"), ("path", "")];
    let info = ServiceInfo::new(SERVICE, &label, &host, "", addr.port(), &more[..])?;
    // Listening on every address: all of them are told, and kept up to date. Else the one.
    Ok(if addr.ip().is_unspecified() {
        info.enable_addr_auto()
    } else {
        ServiceInfo::new(SERVICE, &label, &host, addr.ip(), addr.port(), &more[..])?
    })
}

impl Announcer {
    /// None when only this machine can reach the server, or the network does not let it.
    pub fn start(name: &str, server_id: &str, version: &str, addr: SocketAddr) -> Option<Self> {
        if addr.ip().is_loopback() {
            return None;
        }
        let started = info(name, server_id, version, addr).and_then(|service| {
            let daemon = ServiceDaemon::new()?;
            let name = service.get_fullname().to_string();
            daemon.register(service)?;
            Ok(Self { daemon, name })
        });
        match started {
            Ok(a) => {
                tracing::info!(name = %a.name, "announced on the home network");
                Some(a)
            }
            Err(e) => {
                tracing::warn!(error = %e, "AlphaReign could not be announced on the home network; the apps ask for its address");
                None
            }
        }
    }
}

impl Drop for Announcer {
    fn drop(&mut self) {
        // Take the name back, so the apps do not show a server that is gone. A moment is enough.
        if let Ok(done) = self.daemon.unregister(&self.name) {
            let _ = done.recv_timeout(std::time::Duration::from_millis(500));
        }
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_announcement_says_which_server_it_is() {
        let id = "0123456789abcdef0123456789abcdef";
        let i = info(&"Long name ".repeat(12), id, "0.2.0", "192.0.2.5:8282".parse().unwrap()).unwrap();
        assert_eq!((i.get_port(), i.get_property_val_str("id")), (8282, Some(id)));
        assert!(i.get_fullname().ends_with("._alphareign._tcp.local.") && i.get_fullname().len() < 90);
        assert!(i.get_addresses().iter().any(|a| a.to_string().starts_with("192.0.2.5")));
        assert!(Announcer::start("x", id, "0.2.0", "127.0.0.1:8282".parse().unwrap()).is_none());
    }
}
