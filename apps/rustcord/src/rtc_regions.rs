//! Which voice regions are closest to this PC, for Discord to start calls in.
//!
//! Discord's desktop app does this (RTCLatencyTestManager + RTCRegionStore in its web
//! bundle): 1–31 s after the gateway connects, and every 6 hours after that, it fetches
//! `https://latency.discord.media/rtc?v=2` (candidate regions, nearest first by Discord's
//! guess of where the IP is, with test servers), pings the servers over UDP when the list
//! changed or the last test is an hour old, and sends the ranking as `preferred_region` /
//! `preferred_regions` in every voice join (op 4). Discord in a browser can't ping over
//! UDP and sends neither, so its calls go wherever the IP guess says, which a VPN or a
//! mobile network gets wrong (issue #36: Argentina put on `snam`, ~250 ms, not Brazil).
//!
//! The list request carries no token or Discord headers. Nothing is stored on disk: the
//! test takes about a second.
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const LIST_URL: &str = "https://latency.discord.media/rtc?v=2";
/// The desktop app re-fetches the list this often (360 minutes).
const REFETCH: Duration = Duration::from_secs(6 * 60 * 60);
/// A ranking is redone when it is older than this, even if the list didn't change.
const RETEST: Duration = Duration::from_secs(60 * 60);
const MAX_REGIONS: usize = 16;
const MAX_SERVERS: usize = 5;

#[derive(Default)]
struct State {
    /// Regions fastest first, as measured; `None` until a test got an answer.
    preferred: Option<Vec<String>>,
    /// The list's own order when last tested.
    geo: Vec<String>,
    tested_at: Option<Instant>,
}

/// Shared between the backend's voice joins and the test task.
#[derive(Clone, Default)]
pub struct Regions {
    state: Arc<Mutex<State>>,
    /// The test schedule of the current connection.
    schedule: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
}

impl Regions {
    /// The ranking for op 4's `preferred_regions` (`preferred_region` is its first entry).
    pub fn preferred(&self) -> Option<Vec<String>> {
        self.state.lock().ok()?.preferred.clone()
    }

    /// The gateway connected (READY): test 1–31 s from now, as the desktop app does, then
    /// every 6 hours until the next connection or `stop`.
    pub fn on_connection_open(&self, client: reqwest::Client) {
        let state = self.state.clone();
        let task = tokio::spawn(async move {
            let first = Duration::from_millis(1_000 + rand::random::<u64>() % 30_000);
            tokio::time::sleep(first).await;
            loop {
                refresh(&state, &client).await;
                tokio::time::sleep(REFETCH).await;
            }
        });
        let old = self
            .schedule
            .lock()
            .ok()
            .and_then(|mut s| s.replace(task.abort_handle()));
        if let Some(old) = old {
            old.abort();
        }
    }

    /// Logged out: no more tests. A test under way stops at once, before it stores
    /// anything. The ranking is this PC's, not the account's, so it stays.
    pub fn stop(&self) {
        if let Some(task) = self.schedule.lock().ok().and_then(|mut s| s.take()) {
            task.abort();
        }
    }
}

/// A single comparison from the voice panel, independent of the join ranking.
pub async fn compare(client: &reqwest::Client) -> Vec<voice::RegionLatency> {
    match fetch(client).await {
        Ok(list) if !list.is_empty() => voice::rank_regions(&list).await,
        _ => Vec::new(),
    }
}

async fn refresh(state: &Mutex<State>, client: &reqwest::Client) {
    let list = match fetch(client).await {
        Ok(list) if !list.is_empty() => list,
        Ok(_) => return log::info!("voice regions: Discord listed none to test"),
        Err(e) => return log::info!("voice regions: couldn't get the list to test ({e})"),
    };
    let geo: Vec<String> = list.iter().map(|r| r.region.clone()).collect();
    let due = state
        .lock()
        .map(|s| should_test(&s, &geo, Instant::now()))
        .unwrap_or(false);
    if !due {
        return;
    }
    let ranked = voice::rank_regions(&list).await;
    // Only regions that answered go to Discord: one that didn't is no preference.
    let measured: Vec<String> = ranked
        .iter()
        .filter(|r| r.rtt.is_some())
        .map(|r| r.region.clone())
        .collect();
    let summary = ranked
        .iter()
        .map(|r| match r.rtt {
            Some(rtt) => format!("{} {} ms", r.region, rtt.as_millis()),
            None => format!("{} no answer", r.region),
        })
        .collect::<Vec<_>>()
        .join(", ");
    log::info!(
        "voice regions: {summary} (Discord's guess: {})",
        geo.first().map_or("none", String::as_str)
    );
    if let Ok(mut s) = state.lock() {
        if !measured.is_empty() {
            s.preferred = Some(measured);
            s.geo = geo;
        }
        s.tested_at = Some(Instant::now());
    }
}

/// RTCRegionStore.shouldPerformLatencyTest: no ranking yet, a different list, or an hour.
fn should_test(state: &State, geo: &[String], now: Instant) -> bool {
    state.preferred.is_none()
        || state.geo != geo
        || state
            .tested_at
            .is_none_or(|at| now.saturating_duration_since(at) >= RETEST)
}

async fn fetch(client: &reqwest::Client) -> Result<Vec<voice::RegionServers>, String> {
    let mut response = client
        .get(LIST_URL)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    // A few hundred bytes; anything far bigger isn't the list.
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| e.without_url().to_string())?
    {
        if body.len() + chunk.len() > 64 * 1024 {
            return Err("the answer is too big".into());
        }
        body.extend_from_slice(&chunk);
    }
    let value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|_| "the answer isn't JSON".to_string())?;
    Ok(parse(&value))
}

/// `[{"region": "london", "ips": ["104.29.156.227:19320", …]}, …]`, bounded and checked:
/// region names go back to Discord in op 4.
fn parse(value: &serde_json::Value) -> Vec<voice::RegionServers> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let region = entry["region"].as_str().filter(|name| valid_region(name))?;
            let servers: Vec<SocketAddr> = entry["ips"]
                .as_array()?
                .iter()
                .filter_map(|ip| ip.as_str()?.parse().ok())
                .filter(|address: &SocketAddr| address.port() != 0)
                .take(MAX_SERVERS)
                .collect();
            (!servers.is_empty()).then(|| voice::RegionServers {
                region: region.to_string(),
                servers,
            })
        })
        .take(MAX_REGIONS)
        .collect()
}

/// Discord's region ids: "london", "us-east", "south-korea".
fn valid_region(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_parsed_bounded_and_checked() {
        let value = serde_json::json!([
            {"region": "london", "ips": ["104.29.156.227:19320", "104.29.156.214:19296", "nonsense", "1.2.3.4:0"]},
            {"region": "Bad Name", "ips": ["104.29.153.195:19315"]},
            {"region": "rotterdam", "ips": []},
            {"region": "paris", "ips": ["104.29.134.81:19298"]},
            {"region": 5, "ips": ["104.29.134.81:19298"]},
        ]);
        let list = parse(&value);
        let names: Vec<&str> = list.iter().map(|r| r.region.as_str()).collect();
        assert_eq!(names, ["london", "paris"]);
        assert_eq!(list[0].servers.len(), 2);
        assert!(parse(&serde_json::json!({"region": "london"})).is_empty());
        let many: Vec<_> = (0..40)
            .map(|i| serde_json::json!({"region": format!("r{i}"), "ips": ["104.29.0.1:19300"]}))
            .collect();
        assert_eq!(parse(&serde_json::Value::Array(many)).len(), MAX_REGIONS);
    }

    #[test]
    fn a_test_is_due_without_a_ranking_for_a_new_list_or_after_an_hour() {
        let now = Instant::now();
        let geo = vec!["london".to_string(), "paris".to_string()];
        assert!(should_test(&State::default(), &geo, now));
        let tested = State {
            preferred: Some(vec!["paris".into()]),
            geo: geo.clone(),
            tested_at: Some(now),
        };
        assert!(!should_test(&tested, &geo, now + Duration::from_secs(60)));
        assert!(should_test(&tested, &["paris".to_string()], now));
        assert!(should_test(&tested, &geo, now + RETEST));
    }
}
