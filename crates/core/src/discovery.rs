//! LAN discovery: advertise and browse `_mdesk._udp` over mDNS.

use std::{collections::HashMap, net::SocketAddr};

use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent, ServiceInfo};
use tokio::sync::mpsc::UnboundedSender;

use crate::{DeviceKind, Event, PROTOCOL_VERSION, Result};

const SERVICE: &str = "_mdesk._udp.local.";
/// For devices that vanish without a goodbye (crash, sleep): they expire within about a minute.
/// Shorter means more refresh queries on every device.
const TTL: u32 = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct NearbyDevice {
    pub name: String,
    pub kind: DeviceKind,
    pub fingerprint: String,
    pub version: u32,
    pub addr: SocketAddr,
}

pub(crate) struct Discovery {
    daemon: ServiceDaemon,
    fingerprint: String,
    port: u16,
}

impl NearbyDevice {
    /// Reads a device's TXT record. Anything malformed is ignored: it comes from anyone on the LAN.
    pub(crate) fn read<'a>(txt: impl Fn(&str) -> Option<&'a str>, addr: SocketAddr) -> Option<Self> {
        let fingerprint = txt("fp")?;
        if fingerprint.len() != 64 || !fingerprint.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        Some(Self {
            name: txt("name")?.to_owned(),
            kind: DeviceKind::parse(txt("kind")?)?,
            fingerprint: fingerprint.to_owned(),
            version: txt("v")?.parse().ok()?,
            addr,
        })
    }
}

/// What a device says about itself.
pub(crate) fn txt(name: &str, fingerprint: &str) -> [(&'static str, String); 4] {
    let kind = DeviceKind::this().as_str().to_owned();
    [("name", name.to_owned()), ("kind", kind), ("fp", fingerprint.to_owned()), ("v", PROTOCOL_VERSION.to_string())]
}

impl Discovery {
    /// Advertises this device and sends `Event::Nearby` / `Event::NearbyGone` for others.
    pub(crate) fn start(name: &str, fingerprint: &str, port: u16, tx: UnboundedSender<Event>) -> Result<Self> {
        let this = Self { daemon: ServiceDaemon::new()?, fingerprint: fingerprint.to_owned(), port };
        this.announce(name)?;
        let browse = this.daemon.browse(SERVICE)?;
        let me = fingerprint.to_owned();
        tokio::spawn(async move {
            // mDNS names to devices: removals only carry the name, and refreshes repeat devices.
            let mut seen = HashMap::new();
            while let Ok(event) = browse.recv_async().await {
                let event = match event {
                    ServiceEvent::ServiceResolved(s) => match parse(&s) {
                        Some(d) if d.fingerprint != me && seen.get(s.get_fullname()) != Some(&d) => {
                            seen.insert(s.get_fullname().to_owned(), d.clone());
                            Event::Nearby(d)
                        }
                        _ => continue,
                    },
                    ServiceEvent::ServiceRemoved(_, name) => match seen.remove(&name) {
                        Some(d) => Event::NearbyGone(d.fingerprint),
                        None => continue,
                    },
                    _ => continue,
                };
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
        Ok(this)
    }

    /// Again with another name replaces what it said before.
    pub(crate) fn announce(&self, name: &str) -> Result<()> {
        let instance = &self.fingerprint[..16];
        let txt = txt(name, &self.fingerprint);
        let mut info = ServiceInfo::new(SERVICE, instance, &format!("{instance}.local."), "", self.port, &txt[..])?.enable_addr_auto();
        info.set_host_ttl(TTL)?;
        info.set_other_ttl(TTL)?;
        Ok(self.daemon.register(info)?)
    }

    /// Sends goodbye packets, so peers drop us at once instead of waiting for expiry.
    pub(crate) async fn shutdown(&self) {
        if let Ok(done) = self.daemon.shutdown() {
            let _ = done.recv_async().await;
        }
    }
}

fn parse(s: &ResolvedService) -> Option<NearbyDevice> {
    let addr = SocketAddr::new(s.get_addresses_v4().into_iter().min()?.into(), s.get_port());
    NearbyDevice::read(|key| s.get_property_val_str(key), addr)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::{sync::mpsc::unbounded_channel, time::timeout};

    use super::*;

    fn resolved(txt: &[(&str, &str)]) -> ResolvedService {
        ServiceInfo::new(SERVICE, "x", "x.local.", "192.168.1.9", 47123, txt).unwrap().as_resolved_service()
    }

    #[test]
    fn txt_round_trip_and_garbage_rejected() {
        let fp = "0f".repeat(32);
        let good = [("name", "Desk PC"), ("kind", "windows"), ("fp", fp.as_str()), ("v", "1")];
        assert_eq!(
            parse(&resolved(&good)),
            Some(NearbyDevice {
                name: "Desk PC".into(),
                kind: DeviceKind::Windows,
                fingerprint: fp.clone(),
                version: 1,
                addr: "192.168.1.9:47123".parse().unwrap(),
            })
        );
        let short_fp = [("name", "x"), ("kind", "mac"), ("fp", "abc"), ("v", "1")];
        let bad_kind = [("name", "x"), ("kind", "toaster"), ("fp", fp.as_str()), ("v", "1")];
        let no_version = [("name", "x"), ("kind", "mac"), ("fp", fp.as_str())];
        for txt in [&short_fp[..], &bad_kind[..], &no_version[..]] {
            assert_eq!(parse(&resolved(txt)), None);
        }
    }

    /// Needs multicast on the machine running the tests (it uses the real mDNS port).
    #[tokio::test]
    async fn two_instances_see_each_other_then_goodbye() {
        let (a_fp, b_fp) = ("a1".repeat(32), "b2".repeat(32));
        let (a_tx, mut a_rx) = unbounded_channel();
        let (b_tx, _b_rx) = unbounded_channel();
        let _a = Discovery::start("A", &a_fp, 40001, a_tx).unwrap();
        let b = Discovery::start("B", &b_fp, 40002, b_tx).unwrap();

        let found = timeout(Duration::from_secs(3), async {
            loop {
                match a_rx.recv().await.unwrap() {
                    Event::Nearby(d) if d.fingerprint == b_fp => return d,
                    _ => {}
                }
            }
        });
        let d = found.await.expect("B not seen within 3 s");
        assert_eq!((d.name.as_str(), d.kind, d.version, d.addr.port()), ("B", DeviceKind::this(), crate::PROTOCOL_VERSION, 40002));

        b.shutdown().await;
        let gone = timeout(Duration::from_secs(10), async {
            while !matches!(a_rx.recv().await.unwrap(), Event::NearbyGone(fp) if fp == b_fp) {}
        });
        gone.await.expect("B not gone within 10 s");
    }
}
