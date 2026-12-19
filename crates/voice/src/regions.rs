// RustCord's own (MIT OR Apache-2.0). See crates/voice/NOTICE.md.
//! Which voice regions are closest, measured as Discord's desktop app measures them.
//!
//! Discord lists a few candidate regions (`https://latency.discord.media/rtc?v=2`, nearest
//! first by its guess of where the IP is) with test servers for each. The desktop app sends
//! every server a voice IP discovery request over UDP, ranks the regions by how fast they
//! answer, and puts that ranking in its voice joins (`preferred_regions`), so Discord starts
//! a call in the region that is really closest. A browser cannot send UDP and leaves it to
//! the IP guess, which a VPN, a mobile network or a thin GeoIP database gets wrong.
use std::{
    collections::HashMap,
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::net::UdpSocket;

/// Requests per server; each region has up to five servers.
const ROUNDS: usize = 3;
const ROUND_GAP: Duration = Duration::from_millis(50);
/// How long to wait for answers after the last request.
const WAIT: Duration = Duration::from_millis(1000);
/// Bounds work and packets on a list that came over the network.
const MAX_REGIONS: usize = 16;
const MAX_SERVERS: usize = 5;

/// A region and the servers to test it with.
#[derive(Clone, Debug)]
pub struct RegionServers {
    pub region: String,
    pub servers: Vec<SocketAddr>,
}

/// A region's measured round trip (the median of its answers), or `None` when no server
/// answered.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionLatency {
    pub region: String,
    pub rtt: Option<Duration>,
}

/// Measures every region and returns them fastest first. Regions that never answered keep
/// Discord's order after the measured ones. Every region is unanswered when UDP is blocked.
pub async fn rank_regions(regions: &[RegionServers]) -> Vec<RegionLatency> {
    let regions = &regions[..regions.len().min(MAX_REGIONS)];
    let samples = measure(regions).await;
    rank(regions, &samples)
}

fn rank(regions: &[RegionServers], samples: &HashMap<usize, Vec<Duration>>) -> Vec<RegionLatency> {
    let mut ranked: Vec<RegionLatency> = regions
        .iter()
        .enumerate()
        .map(|(index, region)| RegionLatency {
            region: region.region.clone(),
            rtt: samples.get(&index).and_then(|rtts| median(rtts)),
        })
        .collect();
    // Stable: equal times keep Discord's order.
    ranked.sort_by_key(|region| region.rtt.unwrap_or(Duration::MAX));
    ranked
}

fn median(samples: &[Duration]) -> Option<Duration> {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    sorted.get(sorted.len() / 2).copied()
}

/// One request: which region it tests, where it went, when, and whether it was answered.
struct Probe {
    region: usize,
    server: SocketAddr,
    sent: Instant,
    answered: bool,
}

/// Round trips per region (by index into `regions`).
async fn measure(regions: &[RegionServers]) -> HashMap<usize, Vec<Duration>> {
    let servers: Vec<(usize, SocketAddr)> = regions
        .iter()
        .enumerate()
        .flat_map(|(index, region)| {
            region
                .servers
                .iter()
                .take(MAX_SERVERS)
                .map(move |server| (index, *server))
        })
        .filter(|(_, server)| crate::transport::public_ip(server.ip()) && server.port() != 0)
        .collect();
    let v4 = if servers.iter().any(|(_, s)| s.is_ipv4()) {
        UdpSocket::bind("0.0.0.0:0").await.ok()
    } else {
        None
    };
    let v6 = if servers.iter().any(|(_, s)| s.is_ipv6()) {
        UdpSocket::bind("[::]:0").await.ok()
    } else {
        None
    };
    let mut probes: Vec<Probe> = Vec::with_capacity(servers.len() * ROUNDS);
    let mut samples: HashMap<usize, Vec<Duration>> = HashMap::new();
    let (mut sent, mut answers) = (0usize, 0usize);
    for round in 0..ROUNDS {
        for (region, server) in &servers {
            let socket = if server.is_ipv4() {
                v4.as_ref()
            } else {
                v6.as_ref()
            };
            let Some(socket) = socket else { continue };
            // The request's SSRC names the probe: the answer echoes it back.
            let id = probes.len() as u32 + 1;
            let ok = socket
                .send_to(&crate::transport::discovery_request(id), server)
                .await
                .is_ok();
            sent += usize::from(ok);
            probes.push(Probe {
                region: if ok { *region } else { usize::MAX },
                server: *server,
                sent: Instant::now(),
                answered: false,
            });
        }
        let gap = if round + 1 < ROUNDS { ROUND_GAP } else { WAIT };
        let until = tokio::time::Instant::now() + gap;
        // Every request answered: no reason to wait out the last window.
        while round + 1 < ROUNDS || answers < sent {
            let answer = tokio::select! {
                answer = receive(v4.as_ref()) => answer,
                answer = receive(v6.as_ref()) => answer,
                _ = tokio::time::sleep_until(until) => break,
            };
            let Some((packet, from)) = answer else {
                continue;
            };
            if let Some(probe) = answered(&packet, from, &mut probes) {
                samples
                    .entry(probe.region)
                    .or_default()
                    .push(probe.sent.elapsed());
                answers += 1;
            }
        }
    }
    samples
}

/// One datagram of discovery-answer size (others are ignored).
async fn receive(socket: Option<&UdpSocket>) -> Option<([u8; 74], SocketAddr)> {
    let Some(socket) = socket else {
        return std::future::pending().await;
    };
    let mut packet = [0u8; 128];
    // Windows reports an ICMP "port unreachable" as a failed receive: skip it.
    let (length, from) = socket.recv_from(&mut packet).await.ok()?;
    let mut answer = [0u8; 74];
    answer.copy_from_slice(packet.get(..74).filter(|_| length == 74)?);
    Some((answer, from))
}

/// The probe an IP discovery answer belongs to: right size and type, an SSRC RustCord sent,
/// from the server that request went to, and not answered already (a duplicate isn't a
/// second measurement).
fn answered<'a>(packet: &[u8], from: SocketAddr, probes: &'a mut [Probe]) -> Option<&'a Probe> {
    if packet.len() != 74 || packet[..4] != [0, 2, 0, 70] {
        return None;
    }
    let id = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]) as usize;
    let probe = probes.get_mut(id.checked_sub(1)?)?;
    if probe.region == usize::MAX || probe.server != from || probe.answered {
        return None;
    }
    probe.answered = true;
    Some(probe)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(name: &str, servers: Vec<SocketAddr>) -> RegionServers {
        RegionServers {
            region: name.into(),
            servers,
        }
    }

    #[test]
    fn ranking_is_by_median_and_keeps_discords_order_for_ties_and_silence() {
        let ms = Duration::from_millis;
        let regions = [
            region("london", vec![]),
            region("rotterdam", vec![]),
            region("paris", vec![]),
            region("brussels", vec![]),
        ];
        let samples = HashMap::from([
            // One slow outlier doesn't make London slow.
            (0, vec![ms(30), ms(29), ms(400)]),
            (1, vec![ms(24), ms(25), ms(26)]),
            (3, vec![ms(30), ms(31), ms(29)]),
        ]);
        let ranked = rank(&regions, &samples);
        let names: Vec<&str> = ranked.iter().map(|r| r.region.as_str()).collect();
        assert_eq!(names, ["rotterdam", "london", "brussels", "paris"]);
        assert_eq!(ranked[0].rtt, Some(ms(25)));
        assert_eq!(ranked[3].rtt, None);
    }

    #[test]
    fn answers_must_match_a_sent_probe_and_its_server() {
        let server: SocketAddr = "104.29.156.227:19320".parse().unwrap();
        let other: SocketAddr = "104.29.156.228:19320".parse().unwrap();
        let mut probes = [Probe {
            region: 2,
            server,
            sent: Instant::now(),
            answered: false,
        }];
        let mut reply = [0u8; 74];
        reply[..4].copy_from_slice(&[0, 2, 0, 70]);
        reply[4..8].copy_from_slice(&1u32.to_be_bytes());
        // From somewhere else, an unknown SSRC, a request instead of an answer, cut short.
        assert!(answered(&reply, other, &mut probes).is_none());
        reply[4..8].copy_from_slice(&2u32.to_be_bytes());
        assert!(answered(&reply, server, &mut probes).is_none());
        reply[4..8].copy_from_slice(&0u32.to_be_bytes());
        assert!(answered(&reply, server, &mut probes).is_none());
        reply[4..8].copy_from_slice(&1u32.to_be_bytes());
        reply[1] = 1;
        assert!(answered(&reply, server, &mut probes).is_none());
        reply[1] = 2;
        assert!(answered(&reply[..73], server, &mut probes).is_none());
        assert_eq!(
            answered(&reply, server, &mut probes).map(|p| p.region),
            Some(2)
        );
        // The same answer again is a duplicate.
        assert!(answered(&reply, server, &mut probes).is_none());
    }

    #[tokio::test]
    async fn a_local_echo_server_is_measured_and_a_silent_region_is_last() {
        let echo = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = echo.local_addr().unwrap();
        tokio::spawn(async move {
            let mut packet = [0u8; 128];
            while let Ok((length, from)) = echo.recv_from(&mut packet).await {
                if length == 74 && packet[..4] == [0, 1, 0, 70] {
                    packet[1] = 2;
                    let _ = echo.send_to(&packet[..74], from).await;
                }
            }
        });
        // Loopback isn't a public address, so measure() would skip it: call the parts.
        let regions = [region("silent", vec![]), region("local", vec![address])];
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut probes = Vec::new();
        let mut samples: HashMap<usize, Vec<Duration>> = HashMap::new();
        let mut packet = [0u8; 128];
        for _ in 0..ROUNDS {
            let id = probes.len() as u32 + 1;
            socket
                .send_to(&crate::transport::discovery_request(id), address)
                .await
                .unwrap();
            probes.push(Probe {
                region: 1,
                server: address,
                sent: Instant::now(),
                answered: false,
            });
            let (length, from) = socket.recv_from(&mut packet).await.unwrap();
            let probe = answered(&packet[..length], from, &mut probes).unwrap();
            samples
                .entry(probe.region)
                .or_default()
                .push(probe.sent.elapsed());
        }
        let ranked = rank(&regions, &samples);
        assert_eq!(ranked[0].region, "local");
        assert!(ranked[0].rtt.is_some());
        assert_eq!(
            ranked[1],
            RegionLatency {
                region: "silent".into(),
                rtt: None
            }
        );
    }
}
