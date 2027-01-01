//! LAN-only measurement protocol shared by the Windows app and the headless peer.
mod client;
mod discovery;
mod host;
mod server;
mod session;

pub use discovery::{Adapter, adapters};
pub use host::Host;
pub use session::Snapshot;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const BLOCK: usize = 8 * 1024 * 1024;
pub const ROUNDS: usize = 6;
pub const PROBES: usize = 6;
const REQUEST: Duration = Duration::from_secs(20);
const RUN: Duration = Duration::from_secs(90);
const SESSION: Duration = Duration::from_secs(30 * 60);
const MAX_PEERS: usize = 16;

fn nonce() -> Result<String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Cannot create a local invitation."))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn valid_name(text: &str) -> bool {
    (1..=32).contains(&text.chars().count())
        && text.trim() == text
        && text.chars().any(char::is_alphanumeric)
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-'".contains(c))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Link {
    #[serde(rename = "Wi-Fi")]
    Wifi,
    Ethernet,
    PC,
    Companion,
    Browser,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub name: String,
    pub link: Link,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Room {
    pub name: String,
    pub cell: usize,
}

impl Room {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.cell < 9 && valid_name(&self.name),
            "Pick a map square and enter a room name (1-32 letters, digits, spaces or . _ - ')."
        );
        Ok(())
    }
}

// Both clients send durations, never calculated rates. All summaries and saved
// comparisons use the same byte counts and elapsed-time weighting.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Samples {
    pub idle: Vec<u64>,
    pub down: Vec<u64>,
    pub up: Vec<u64>,
    pub loaded: Vec<u64>,
}

impl Samples {
    fn valid_prefix(&self) -> bool {
        let count = self.down.len() + self.up.len();
        self.idle.len() <= PROBES
            && (count == 0 || self.idle.len() == PROBES)
            && self.down.len() <= ROUNDS
            && (self.up.is_empty() || self.down.len() == ROUNDS)
            && self.up.len() <= ROUNDS
            && self.loaded.len() == count
            && [&self.idle, &self.down, &self.up, &self.loaded]
                .iter()
                .all(|values| {
                    values
                        .iter()
                        .all(|&us| (1..=REQUEST.as_micros() as u64).contains(&us))
                })
    }

    pub fn complete(&self) -> bool {
        self.up.len() == ROUNDS && self.valid_prefix()
    }

    pub fn metrics(&self) -> [Option<f64>; 5] {
        let rate = |times: &[u64]| {
            (!times.is_empty())
                .then(|| (8 * BLOCK * times.len()) as f64 / times.iter().sum::<u64>() as f64)
        };
        let median = |times: &[u64]| {
            (!times.is_empty()).then(|| {
                let mut sorted = times.to_vec();
                sorted.sort_unstable();
                (sorted[sorted.len() / 2] + sorted[(sorted.len() - 1) / 2]) as f64 / 2000.
            })
        };
        let jitter = (self.idle.len() > 1).then(|| {
            self.idle
                .windows(2)
                .map(|w| w[0].abs_diff(w[1]))
                .sum::<u64>() as f64
                / ((self.idle.len() - 1) * 1000) as f64
        });
        [
            rate(&self.down),
            rate(&self.up),
            median(&self.idle),
            jitter,
            median(&self.loaded),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultEntry {
    pub utc: i64,
    pub device: Device,
    pub room: Option<Room>,
    pub samples: Samples,
}

impl ResultEntry {
    pub fn valid(&self) -> bool {
        (1..=253_402_300_799).contains(&self.utc)
            && valid_name(&self.device.name)
            && self.room.as_ref().is_none_or(|r| r.validate().is_ok())
            && self.samples.complete()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unequal_samples_are_time_weighted_and_missing_measurements_stay_empty() {
        let mut samples = Samples {
            idle: vec![3000, 1000, 2000, 4000, 5000, 6000],
            down: vec![500_000, 1_500_000],
            loaded: vec![8000, 4000],
            ..Default::default()
        };
        assert_eq!(
            samples.metrics(),
            [Some(67.108864), None, Some(3.5), Some(1.4), Some(6.)]
        );
        assert!(samples.valid_prefix());
        samples.up.push(0);
        assert!(!samples.valid_prefix());
        assert!(!samples.complete());
    }
}
