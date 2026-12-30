use crate::{
    consent::Confirmed,
    measurement::{
        Live, ORIGIN, PROBES, Plan, REQUEST_TIMEOUT, Reading, Sample, Stage, TEST_TIMEOUT,
    },
};
use bytes::Bytes;
use reqwest::{
    Client, Method, Request, Response, Url,
    header::{ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, HeaderValue},
};
use std::{fmt, time::Duration};
use tokio::{
    runtime::Builder,
    sync::oneshot,
    time::{Instant, timeout_at},
};

const MAX_ACK: u32 = 8192;

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Canceled,
    Timeout,
    Connect,
    Client,
    Interrupted,
    Http(u16),
    InvalidResponse,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Canceled => "Test canceled. Traffic already transferred can still count toward your data plan.",
            Self::Timeout => "The test timed out. Try Quick or turn off upload on a slow connection.",
            Self::Connect => "Can't reach Cloudflare directly over HTTPS. Check your connection, clock and network policy, then try again.",
            Self::Client => "Can't start the HTTPS client. Check that Windows and its certificates are up to date.",
            Self::Interrupted => "The transfer stopped before completion. Check your connection and try again.",
            Self::Http(300..=399) => "Cloudflare returned a redirect. No other destination was contacted. Check your network sign-in.",
            Self::Http(429) => "Cloudflare is limiting tests. Please wait before trying again.",
            Self::Http(status) => return write!(f, "Cloudflare returned HTTP {status}. Check your network access or try later."),
            Self::InvalidResponse => "The reply was encoded, incomplete or unexpected. Check for a sign-in page or filtering, then try again.",
        })
    }
}

type Result<T> = std::result::Result<T, Failure>;

fn transport_error(error: reqwest::Error) -> Failure {
    if error.is_timeout() {
        Failure::Timeout
    } else if error.is_connect() {
        Failure::Connect
    } else {
        Failure::Interrupted
    }
}

enum Operation {
    Get(u32),
    Post(Bytes),
}

fn request(operation: Operation) -> Result<Request> {
    let (method, url, body) = match operation {
        Operation::Get(bytes) => (Method::GET, format!("{ORIGIN}/__down?bytes={bytes}"), None),
        Operation::Post(bytes) => (Method::POST, format!("{ORIGIN}/__up"), Some(bytes)),
    };
    let mut req = Request::new(method, Url::parse(&url).map_err(|_| Failure::Client)?);
    let headers = req.headers_mut();
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store"),
    );
    if let Some(bytes) = body {
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        *req.body_mut() = Some(bytes.into());
    }
    Ok(req)
}

struct Reply<B> {
    status: u16,
    unexpected_type: bool,
    length: Option<u64>,
    body: B,
}

trait Body {
    async fn next(&mut self) -> Result<Option<Bytes>>;
}

trait Transport {
    type Reader: Body;
    async fn send(&mut self, op: Operation) -> Result<Reply<Self::Reader>>;
}

struct Cloudflare(Client);

impl Cloudflare {
    fn new() -> Result<Self> {
        Client::builder()
            .https_only(true)
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .referer(false)
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .connect_timeout(Duration::from_secs(8))
            .read_timeout(Duration::from_secs(12))
            .timeout(REQUEST_TIMEOUT)
            .pool_max_idle_per_host(1)
            .build()
            .map(Self)
            .map_err(|_| Failure::Client)
    }
}

impl Body for Response {
    async fn next(&mut self) -> Result<Option<Bytes>> {
        self.chunk().await.map_err(transport_error)
    }
}

impl Transport for Cloudflare {
    type Reader = Response;

    async fn send(&mut self, op: Operation) -> Result<Reply<Response>> {
        let body = self
            .0
            .execute(request(op)?)
            .await
            .map_err(transport_error)?;
        let headers = body.headers();
        let encoded = headers
            .get_all(CONTENT_ENCODING)
            .iter()
            .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"));
        let html = headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.to_ascii_lowercase().starts_with("text/html"));
        Ok(Reply {
            status: body.status().as_u16(),
            unexpected_type: encoded || html,
            length: body.content_length(),
            body,
        })
    }
}

fn synthetic(size: u32) -> Bytes {
    // Fixed synthetic pattern, independent of the machine, its clock and the user.
    let mut pattern = 0x4a7b_03e9_u32;
    let mut out = Vec::with_capacity(size as usize);
    while out.len() < size as usize {
        pattern ^= pattern << 13;
        pattern ^= pattern >> 17;
        pattern ^= pattern << 5;
        out.extend_from_slice(&pattern.to_le_bytes());
    }
    out.truncate(size as usize);
    out.into()
}

async fn transfer(
    wire: &mut impl Transport,
    op: Operation,
    mut progress: impl FnMut(u32),
) -> Result<Sample> {
    let (upload, bytes, max_reply) = match &op {
        Operation::Get(bytes) => (false, *bytes, *bytes),
        Operation::Post(payload) => (true, payload.len() as u32, MAX_ACK),
    };
    let start = Instant::now();
    let mut reply = wire.send(op).await?;
    let valid_status = if upload {
        (200..300).contains(&reply.status)
    } else {
        reply.status == 200 || (bytes == 0 && reply.status == 204)
    };
    if !valid_status {
        return Err(Failure::Http(reply.status));
    }
    if reply.unexpected_type
        || reply
            .length
            .is_some_and(|n| n > u64::from(max_reply) || (!upload && n != u64::from(bytes)))
    {
        return Err(Failure::InvalidResponse);
    }
    let mut received = 0;
    while let Some(chunk) = reply.body.next().await? {
        if chunk.len() > (max_reply - received) as usize {
            return Err(Failure::InvalidResponse);
        }
        received += chunk.len() as u32;
        if !upload {
            progress(received);
        }
    }
    if (!upload && received != bytes) || reply.length.is_some_and(|n| n != u64::from(received)) {
        return Err(Failure::InvalidResponse);
    }
    let micros = start.elapsed().as_micros().max(1) as u64;
    Ok(Sample { bytes, micros })
}

async fn measure(
    wire: &mut impl Transport,
    plan: Plan,
    mut stop: oneshot::Receiver<()>,
    mut publish: impl FnMut(Live),
) -> Result<Reading> {
    let deadline = Instant::now() + TEST_TIMEOUT;
    let mut live = Live::new(plan);
    let payload = synthetic(plan.upload_size());
    for index in 0..plan.requests() {
        let (stage, op) = if index == 0 {
            (Stage::Warmup, Operation::Get(0))
        } else if index <= PROBES {
            (Stage::Latency, Operation::Get(0))
        } else if index <= PROBES + plan.rounds() {
            (Stage::Download, Operation::Get(plan.download_size()))
        } else {
            (Stage::Upload, Operation::Post(payload.clone()))
        };
        live.stage = stage;
        live.completed = index;
        live.partial_down = 0;
        publish(live.clone());
        let mut last = Instant::now();
        if last >= deadline {
            return Err(Failure::Timeout);
        }
        let cutoff = deadline.min(last + REQUEST_TIMEOUT);
        let sample = tokio::select! {
            biased;
            _ = &mut stop => return Err(Failure::Canceled),
            result = timeout_at(cutoff, transfer(wire, op, |bytes| {
                if last.elapsed() >= Duration::from_millis(80) {
                    live.partial_down = bytes;
                    publish(live.clone());
                    last = Instant::now();
                }
            })) => result.map_err(|_| Failure::Timeout)??,
        };
        if Instant::now() > cutoff {
            return Err(Failure::Timeout);
        }
        match stage {
            Stage::Warmup => {}
            Stage::Latency => live.reading.latency_us.push(sample.micros),
            Stage::Download => live.reading.down.push(sample),
            Stage::Upload => live.reading.up.push(sample),
        }
    }
    live.reading.completed_utc = time::OffsetDateTime::now_utc().unix_timestamp();
    Ok(live.reading)
}

pub fn run(
    confirmed: Confirmed,
    stop: oneshot::Receiver<()>,
    publish: impl FnMut(Live),
) -> Result<Reading> {
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Failure::Client)?;
    let result = runtime.block_on(async {
        let mut endpoint = Cloudflare::new()?;
        measure(&mut endpoint, confirmed.plan(), stop, publish).await
    });
    runtime.shutdown_timeout(Duration::from_millis(250));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measurement::{Metric, Profile};
    use std::collections::VecDeque;
    use tokio::time::advance;

    struct Chunks(VecDeque<Result<Bytes>>);

    impl Body for Chunks {
        async fn next(&mut self) -> Result<Option<Bytes>> {
            self.0.pop_front().transpose()
        }
    }

    #[derive(Default)]
    struct Fixture {
        elapsed_ms: VecDeque<u64>,
        downloads: Vec<u32>,
        uploads: Vec<Bytes>,
        replacement: Option<Result<Reply<Chunks>>>,
        stalled: bool,
    }

    impl Transport for Fixture {
        type Reader = Chunks;

        async fn send(&mut self, op: Operation) -> Result<Reply<Chunks>> {
            let length = match op {
                Operation::Get(n) => {
                    self.downloads.push(n);
                    n as usize
                }
                Operation::Post(bytes) => {
                    self.uploads.push(bytes);
                    2
                }
            };
            if self.stalled {
                return std::future::pending().await;
            }
            advance(Duration::from_millis(
                self.elapsed_ms.pop_front().unwrap_or(10),
            ))
            .await;
            if let Some(replacement) = self.replacement.take() {
                return replacement;
            }
            let mut chunks = VecDeque::new();
            if length > 0 {
                let bytes = Bytes::from(vec![42; length]);
                chunks.push_back(Ok(bytes.slice(..length / 2)));
                chunks.push_back(Ok(bytes.slice(length / 2..)));
            }
            Ok(Reply {
                status: 200,
                length: Some(length as u64),
                unexpected_type: false,
                body: Chunks(chunks),
            })
        }
    }

    fn quick(upload: bool) -> Plan {
        Plan {
            profile: Profile::Quick,
            upload,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn full_run_counts_split_bodies_excludes_warmup_and_weights_by_time() {
        let plan = quick(true);
        let mut wire = Fixture {
            elapsed_ms: [999, 11, 13, 12, 16, 18, 14, 100, 200, 300, 100, 100, 100].into(),
            ..Default::default()
        };
        let (_stop, receiver) = oneshot::channel();
        let mut snapshots = Vec::new();
        let reading = measure(&mut wire, plan, receiver, |p| snapshots.push(p))
            .await
            .unwrap();
        assert!(reading.valid());
        assert_eq!(reading.latency(), Some(13.5));
        assert_eq!(reading.jitter(), Some(2.6));
        assert_eq!(Metric::Download.value(&reading), Some(40.));
        assert_eq!(Metric::Upload.value(&reading), Some(20.));
        assert_eq!(wire.downloads.iter().sum::<u32>(), plan.max_down());
        assert_eq!(
            wire.uploads.iter().map(Bytes::len).sum::<usize>(),
            plan.max_up() as usize
        );
        assert_eq!(wire.downloads.len() + wire.uploads.len(), plan.requests());
        assert!(
            wire.uploads
                .iter()
                .all(|payload| payload == &wire.uploads[0])
        );
        assert!(snapshots.iter().any(|s| s.partial_down == 500_000));
        assert!(
            snapshots
                .windows(2)
                .all(|w| w[1].progress() >= w[0].progress())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn opt_out_never_sends_a_post_or_invents_zero_upload_speed() {
        let mut wire = Fixture {
            replacement: Some(Ok(Reply {
                status: 204,
                length: Some(0),
                unexpected_type: false,
                body: Chunks(VecDeque::new()),
            })),
            ..Default::default()
        };
        let (_stop, receiver) = oneshot::channel();
        let reading = measure(&mut wire, quick(false), receiver, |p| {
            assert_ne!(p.stage, Stage::Upload);
            assert_eq!(p.up_bytes(), 0);
        })
        .await
        .unwrap();
        assert!(reading.valid());
        assert!(wire.uploads.is_empty());
        assert_eq!(Metric::Upload.value(&reading), None);
        assert_eq!(reading.jitter(), Some(0.));
    }

    #[test]
    fn requests_contain_only_the_fixed_https_routes_and_generated_payload() {
        let data = synthetic(37);
        let get = request(Operation::Get(1_000_000)).unwrap();
        let post = request(Operation::Post(data.clone())).unwrap();
        assert_eq!(
            get.url().as_str(),
            "https://speed.cloudflare.com/__down?bytes=1000000"
        );
        assert_eq!(post.url().as_str(), "https://speed.cloudflare.com/__up");
        assert_eq!(post.body().and_then(|b| b.as_bytes()), Some(data.as_ref()));
        assert!(get.body().is_none());
        for req in [get, post] {
            assert_eq!(req.headers()[ACCEPT_ENCODING], "identity");
            for header in ["authorization", "user-agent", "cookie", "referer"] {
                assert!(!req.headers().contains_key(header));
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn rejects_redirects_encoded_data_size_errors_and_interrupted_streams() {
        for (status, length, unexpected_type, body, expected) in [
            (204, Some(0), false, Ok(""), Failure::Http(204)),
            (302, None, false, Ok(""), Failure::Http(302)),
            (429, None, false, Ok(""), Failure::Http(429)),
            (200, None, true, Ok("abcd"), Failure::InvalidResponse),
            (200, Some(5), false, Ok("abcd"), Failure::InvalidResponse),
            (200, None, false, Ok("abcde"), Failure::InvalidResponse),
            (200, Some(4), false, Ok("abc"), Failure::InvalidResponse),
            (
                200,
                None,
                false,
                Err(Failure::Interrupted),
                Failure::Interrupted,
            ),
        ] {
            let mut wire = Fixture {
                replacement: Some(Ok(Reply {
                    status,
                    length,
                    unexpected_type,
                    body: Chunks([body.map(Bytes::from)].into()),
                })),
                ..Default::default()
            };
            assert_eq!(
                transfer(&mut wire, Operation::Get(4), |_| {}).await,
                Err(expected)
            );
            assert_eq!(wire.downloads.len(), 1);
        }
        let mut wire = Fixture {
            replacement: Some(Ok(Reply {
                status: 200,
                length: Some(10_000),
                unexpected_type: false,
                body: Chunks(VecDeque::new()),
            })),
            ..Default::default()
        };
        assert_eq!(
            transfer(&mut wire, Operation::Post(synthetic(20)), |_| {}).await,
            Err(Failure::InvalidResponse)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_stops_pending_transfers_and_can_prevent_the_first_request() {
        let mut wire = Fixture {
            stalled: true,
            ..Default::default()
        };
        let (stop, receiver) = oneshot::channel();
        stop.send(()).unwrap();
        assert_eq!(
            measure(&mut wire, quick(false), receiver, |_| {}).await,
            Err(Failure::Canceled)
        );
        assert!(wire.downloads.is_empty());
        let (stop, receiver) = oneshot::channel();
        let (result, ()) = tokio::join!(measure(&mut wire, quick(true), receiver, |_| {}), async {
            tokio::task::yield_now().await;
            stop.send(()).unwrap();
        });
        assert_eq!(result, Err(Failure::Canceled));
        assert_eq!(wire.downloads, [0]);
        assert!(wire.uploads.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn transport_failures_and_both_deadlines_abort_without_continuing() {
        for (mut wire, expected) in [
            (
                Fixture {
                    replacement: Some(Err(Failure::Connect)),
                    ..Default::default()
                },
                Failure::Connect,
            ),
            (
                Fixture {
                    stalled: true,
                    ..Default::default()
                },
                Failure::Timeout,
            ),
            (
                Fixture {
                    elapsed_ms: [21_000; 7].into(),
                    ..Default::default()
                },
                Failure::Timeout,
            ),
        ] {
            let (_stop, receiver) = oneshot::channel();
            assert_eq!(
                measure(&mut wire, quick(true), receiver, |_| {}).await,
                Err(expected)
            );
            assert!(wire.downloads.iter().all(|&n| n == 0));
            assert!(wire.uploads.is_empty());
        }
    }
}
