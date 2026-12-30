use serde::{Deserialize, Serialize};
use std::time::Duration;
use time::{OffsetDateTime, macros::format_description};

pub const ORIGIN: &str = "https://speed.cloudflare.com";
pub const PROBES: usize = 6;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
pub const TEST_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Profile {
    Quick,
    Standard,
    Extended,
}

impl Profile {
    pub const ALL: [Self; 3] = [Self::Quick, Self::Standard, Self::Extended];

    pub fn name(self) -> &'static str {
        match self {
            Self::Quick => "Quick",
            Self::Standard => "Standard",
            Self::Extended => "Extended",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub profile: Profile,
    pub upload: bool,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            profile: Profile::Standard,
            upload: true,
        }
    }
}

impl Plan {
    pub fn rounds(self) -> usize {
        match self.profile {
            Profile::Quick => 3,
            Profile::Standard => 4,
            Profile::Extended => 5,
        }
    }

    pub fn download_size(self) -> u32 {
        match self.profile {
            Profile::Quick => 1_000_000,
            Profile::Standard => 5_000_000,
            Profile::Extended => 10_000_000,
        }
    }

    pub fn upload_size(self) -> u32 {
        if !self.upload {
            return 0;
        }
        match self.profile {
            Profile::Quick => 250_000,
            Profile::Standard => 1_250_000,
            Profile::Extended => 4_000_000,
        }
    }

    pub fn max_down(self) -> u32 {
        self.download_size() * self.rounds() as u32
    }

    pub fn max_up(self) -> u32 {
        self.upload_size() * self.rounds() as u32
    }

    pub fn requests(self) -> usize {
        1 + PROBES + self.rounds() * if self.upload { 2 } else { 1 }
    }
}

pub fn mb(bytes: u32) -> String {
    let number = format!("{:.2}", f64::from(bytes) / 1_000_000.);
    format!("{} MB", number.trim_end_matches('0').trim_end_matches('.'))
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub bytes: u32,
    pub micros: u64,
}

impl Sample {
    pub fn mbps(self) -> f64 {
        f64::from(self.bytes) * 8. / self.micros as f64
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub plan: Plan,
    pub completed_utc: i64,
    pub latency_us: Vec<u64>,
    pub down: Vec<Sample>,
    pub up: Vec<Sample>,
}

impl Reading {
    pub fn empty(plan: Plan) -> Self {
        Self {
            plan,
            completed_utc: 0,
            latency_us: Vec::new(),
            down: Vec::new(),
            up: Vec::new(),
        }
    }

    pub fn valid(&self) -> bool {
        let within_limit = |&us: &u64| (1..=REQUEST_TIMEOUT.as_micros() as u64).contains(&us);
        let complete = |data: &[Sample], size: u32| {
            let count = if size == 0 { 0 } else { self.plan.rounds() };
            data.len() == count
                && data
                    .iter()
                    .all(|s| s.bytes == size && within_limit(&s.micros))
        };
        self.completed_utc > 0
            && OffsetDateTime::from_unix_timestamp(self.completed_utc).is_ok()
            && self.latency_us.len() == PROBES
            && self.latency_us.iter().all(within_limit)
            && complete(&self.down, self.plan.download_size())
            && complete(&self.up, self.plan.upload_size())
    }

    pub fn timestamp(&self) -> String {
        OffsetDateTime::from_unix_timestamp(self.completed_utc)
            .ok()
            .and_then(|d| {
                d.format(format_description!(
                    "[year]-[month]-[day] [hour]:[minute]:[second]"
                ))
                .ok()
            })
            .unwrap_or_else(|| "Unknown".into())
    }

    pub fn latency(&self) -> Option<f64> {
        let mut times = self.latency_us.clone();
        if times.is_empty() {
            return None;
        }
        times.sort_unstable();
        let lower = times[(times.len() - 1) / 2] as f64;
        let upper = times[times.len() / 2] as f64;
        Some((lower + upper) / 2_000.)
    }

    pub fn jitter(&self) -> Option<f64> {
        let count = self.latency_us.len().saturating_sub(1);
        if count == 0 {
            return None;
        }
        let total: u64 = self
            .latency_us
            .windows(2)
            .map(|pair| pair[0].abs_diff(pair[1]))
            .sum();
        Some(total as f64 / count as f64 / 1_000.)
    }
}

fn throughput(samples: &[Sample]) -> Option<f64> {
    let micros: u64 = samples.iter().map(|s| s.micros).sum();
    let bytes: u32 = samples.iter().map(|s| s.bytes).sum();
    // Decimal megabits per second = bits per microsecond. Weight by elapsed time.
    (micros > 0).then(|| f64::from(bytes) * 8. / micros as f64)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Download,
    Upload,
    Latency,
    Jitter,
}

impl Metric {
    pub const ALL: [Self; 4] = [Self::Download, Self::Upload, Self::Latency, Self::Jitter];

    pub fn name(self) -> &'static str {
        match self {
            Self::Download => "Download",
            Self::Upload => "Upload",
            Self::Latency => "Latency",
            Self::Jitter => "Jitter",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::Download | Self::Upload => "Mbps",
            Self::Latency | Self::Jitter => "ms",
        }
    }

    pub fn value(self, reading: &Reading) -> Option<f64> {
        match self {
            Self::Download => throughput(&reading.down),
            Self::Upload => throughput(&reading.up),
            Self::Latency => reading.latency(),
            Self::Jitter => reading.jitter(),
        }
    }

    pub fn delta(self, current: &Reading, baseline: &Reading) -> Option<(f64, bool)> {
        let difference = self.value(current)? - self.value(baseline)?;
        let better = match self {
            Self::Download | Self::Upload => difference > 0.,
            Self::Latency | Self::Jitter => difference < 0.,
        };
        Some((difference, better))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Warmup,
    Latency,
    Download,
    Upload,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Self::Warmup => "Connecting",
            Self::Latency => "Measuring latency",
            Self::Download => "Downloading",
            Self::Upload => "Uploading",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Live {
    pub reading: Reading,
    pub stage: Stage,
    pub completed: usize,
    pub partial_down: u32,
}

impl Live {
    pub fn new(plan: Plan) -> Self {
        Self {
            reading: Reading::empty(plan),
            stage: Stage::Warmup,
            completed: 0,
            partial_down: 0,
        }
    }

    pub fn progress(&self) -> f32 {
        let fraction = self.partial_down as f32 / self.reading.plan.download_size() as f32;
        (self.completed as f32 + fraction) / self.reading.plan.requests() as f32
    }

    pub fn down_bytes(&self) -> u32 {
        self.reading.down.iter().map(|s| s.bytes).sum::<u32>() + self.partial_down
    }

    pub fn up_bytes(&self) -> u32 {
        self.reading.up.iter().map(|s| s.bytes).sum()
    }
}
