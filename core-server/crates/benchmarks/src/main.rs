//! Benchmark harness: raw Axum vs the framework (specification section 11).
//!
//! ```text
//! cargo run -p benchmarks --release -- run [--runs 3] [--warmup 1] [--measure 3]
//!     [--concurrency 1,100,1000,2000] [--modes direct,memory,tcp] [--out PATH]
//! cargo run -p benchmarks --release -- serve raw|framework   # used internally for TCP runs
//! ```
//!
//! Modes:
//! - `direct`: the business function called directly (no HTTP);
//! - `memory`: the router via `tower::ServiceExt::oneshot` (no sockets);
//! - `tcp`: HTTP/1.1 keep-alive over loopback against a separate server process.
//!
//! Requests alternate between `GET ?name=Long` and `POST {"name":"Long"}`.

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use benchmarks::{
    SearchUserInput, UserService, framework_router, framework_search, raw_router, raw_search,
};
use hdrhistogram::Histogram;
use std::fmt::Write as _;
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tower::ServiceExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum App {
    Raw,
    Framework,
}

impl App {
    fn name(self) -> &'static str {
        match self {
            App::Raw => "raw-axum",
            App::Framework => "framework",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Direct,
    Memory,
    Tcp,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Direct => "direct-handler",
            Mode::Memory => "in-memory-router",
            Mode::Tcp => "tcp-http",
        }
    }
}

struct Config {
    runs: usize,
    warmup: Duration,
    measure: Duration,
    concurrency: Vec<usize>,
    modes: Vec<Mode>,
    out: String,
}

struct Sample {
    mode: Mode,
    app: App,
    concurrency: usize,
    run: usize,
    ok: u64,
    errors: u64,
    throughput: f64,
    p50_us: f64,
    p95_us: f64,
    p99_us: f64,
    cpu_pct: f64,
    rss_mb: f64,
}

#[derive(Clone, Copy)]
struct Window {
    warm_end: Instant,
    end: Instant,
}

struct TaskStats {
    hist: Histogram<u64>,
    ok: u64,
    errors: u64,
}

impl TaskStats {
    fn new() -> Self {
        Self {
            hist: Histogram::new_with_bounds(1, 60_000_000_000, 3).unwrap(),
            ok: 0,
            errors: 0,
        }
    }

    /// Records one operation; returns `false` once the window has ended.
    fn record(&mut self, window: Window, start: Instant, success: bool) -> bool {
        let now = Instant::now();
        if start >= window.warm_end && now <= window.end {
            if success {
                self.ok += 1;
                let nanos = u64::try_from(now.duration_since(start).as_nanos()).unwrap_or(u64::MAX);
                let _ = self.hist.record(nanos.max(1));
            } else {
                self.errors += 1;
            }
        }
        now < window.end
    }
}

fn parse_args() -> Result<(String, Config, Option<String>), String> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "run".to_owned());
    let mut config = Config {
        runs: 3,
        warmup: Duration::from_secs(1),
        measure: Duration::from_secs(3),
        concurrency: vec![1, 100, 1000, 2000],
        modes: vec![Mode::Direct, Mode::Memory, Mode::Tcp],
        out: concat!(env!("CARGO_MANIFEST_DIR"), "/reports/report.md").to_owned(),
    };
    let mut positional = None;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--runs" => config.runs = value()?.parse().map_err(|e| format!("--runs: {e}"))?,
            "--warmup" => {
                config.warmup =
                    Duration::from_secs_f64(value()?.parse().map_err(|e| format!("--warmup: {e}"))?)
            }
            "--measure" => {
                config.measure = Duration::from_secs_f64(
                    value()?.parse().map_err(|e| format!("--measure: {e}"))?,
                )
            }
            "--concurrency" => {
                config.concurrency = value()?
                    .split(',')
                    .map(|c| c.trim().parse().map_err(|e| format!("--concurrency: {e}")))
                    .collect::<Result<_, _>>()?
            }
            "--modes" => {
                config.modes = value()?
                    .split(',')
                    .map(|m| match m.trim() {
                        "direct" => Ok(Mode::Direct),
                        "memory" => Ok(Mode::Memory),
                        "tcp" => Ok(Mode::Tcp),
                        other => Err(format!("unknown mode `{other}`")),
                    })
                    .collect::<Result<_, _>>()?
            }
            "--out" => config.out = value()?,
            other if !other.starts_with("--") && positional.is_none() => {
                positional = Some(other.to_owned())
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok((command, config, positional))
}

#[tokio::main]
async fn main() {
    let (command, config, positional) = match parse_args() {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("error: {error}");
            std::process::exit(2);
        }
    };
    match command.as_str() {
        "serve" => serve(positional.as_deref()).await,
        "run" => run(config).await,
        other => {
            eprintln!("unknown command `{other}`; use `run` or `serve raw|framework`");
            std::process::exit(2);
        }
    }
}

/// Child-process server for TCP runs: prints `PORT <n>` and serves until killed.
async fn serve(app: Option<&str>) {
    let router = match app {
        Some("raw") => raw_router(),
        Some("framework") => framework_router(),
        _ => {
            eprintln!("usage: serve raw|framework");
            std::process::exit(2);
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    println!("PORT {}", listener.local_addr().unwrap().port());
    axum::serve(listener, router).await.expect("serve");
}

async fn spawn_server(app: App) -> (Child, u16) {
    let flag = match app {
        App::Raw => "raw",
        App::Framework => "framework",
    };
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["serve", flag])
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn server process");
    let stdout = child.stdout.take().unwrap();
    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line).await.unwrap();
    let port = line
        .trim()
        .strip_prefix("PORT ")
        .and_then(|p| p.parse().ok())
        .expect("server port");
    (child, port)
}

async fn run(config: Config) {
    if cfg!(debug_assertions) {
        eprintln!("warning: debug build; run with --release for meaningful numbers");
    }
    let mut samples = Vec::new();
    let started = SystemTime::now();
    for &mode in &config.modes {
        let mut servers = Vec::new();
        if mode == Mode::Tcp {
            for app in [App::Raw, App::Framework] {
                servers.push(spawn_server(app).await);
            }
        }
        for &concurrency in &config.concurrency {
            for run in 1..=config.runs {
                // Alternate the order per run to spread drift (thermal, background load) evenly.
                let order = if run % 2 == 1 {
                    [App::Raw, App::Framework]
                } else {
                    [App::Framework, App::Raw]
                };
                for app in order {
                    let target = match app {
                        App::Raw => servers.first(),
                        App::Framework => servers.get(1),
                    };
                    let port = target.map(|(_, port)| *port);
                    let pid = target
                        .and_then(|(child, _)| child.id())
                        .unwrap_or(std::process::id());
                    let sample = measure(mode, app, concurrency, run, &config, port, pid).await;
                    eprintln!(
                        "{:<17} {:<10} c={:<5} run {} -> {:>12.0} req/s  p50 {:>9.2}us  p99 {:>9.2}us  errors {}",
                        mode.name(),
                        app.name(),
                        concurrency,
                        run,
                        sample.throughput,
                        sample.p50_us,
                        sample.p99_us,
                        sample.errors
                    );
                    samples.push(sample);
                }
            }
        }
        for (mut child, _) in servers {
            let _ = child.kill().await;
        }
    }
    let report = render_report(&config, &samples, started).await;
    if let Some(dir) = std::path::Path::new(&config.out).parent() {
        std::fs::create_dir_all(dir).expect("create report directory");
    }
    std::fs::write(&config.out, report).expect("write report");
    eprintln!("report written to {}", config.out);
}

async fn measure(
    mode: Mode,
    app: App,
    concurrency: usize,
    run: usize,
    config: &Config,
    port: Option<u16>,
    pid: u32,
) -> Sample {
    let start = Instant::now();
    let window = Window {
        warm_end: start + config.warmup,
        end: start + config.warmup + config.measure,
    };
    let sampler = std::thread::spawn(move || sample_process(pid, window));

    let router = match app {
        App::Raw => raw_router(),
        App::Framework => framework_router(),
    };
    let service = Arc::new(UserService);
    let tasks: Vec<_> = (0..concurrency)
        .map(|task| {
            let router = router.clone();
            let service = Arc::clone(&service);
            tokio::spawn(async move {
                match mode {
                    Mode::Direct => direct_task(app, service, window).await,
                    Mode::Memory => memory_task(router, task, window).await,
                    Mode::Tcp => tcp_task(port.expect("tcp port"), task, window).await,
                }
            })
        })
        .collect();
    let mut total = TaskStats::new();
    for task in tasks {
        let stats = task.await.expect("benchmark task");
        total.hist.add(&stats.hist).unwrap();
        total.ok += stats.ok;
        total.errors += stats.errors;
    }
    let (cpu_pct, rss_mb) = sampler.join().unwrap();
    let us = |q: f64| total.hist.value_at_quantile(q) as f64 / 1000.0;
    Sample {
        mode,
        app,
        concurrency,
        run,
        ok: total.ok,
        errors: total.errors,
        throughput: total.ok as f64 / config.measure.as_secs_f64(),
        p50_us: us(0.50),
        p95_us: us(0.95),
        p99_us: us(0.99),
        cpu_pct,
        rss_mb,
    }
}

/// Average CPU (% of one core) and peak RSS (MiB) of `pid` during the measurement window.
fn sample_process(pid: u32, window: Window) -> (f64, f64) {
    let pid = Pid::from_u32(pid);
    let kind = ProcessRefreshKind::nothing().with_cpu().with_memory();
    let Ok(mut system) = System::new() else {
        return (f64::NAN, f64::NAN);
    };
    let now = Instant::now();
    if window.warm_end > now {
        std::thread::sleep(window.warm_end - now);
    }
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), false, kind);
    let (mut cpu_sum, mut cpu_n, mut rss_max) = (0.0, 0u32, 0u64);
    while Instant::now() + Duration::from_millis(250) <= window.end {
        std::thread::sleep(Duration::from_millis(250));
        system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), false, kind);
        if let Some(process) = system.process(pid) {
            cpu_sum += f64::from(process.cpu_usage());
            cpu_n += 1;
            rss_max = rss_max.max(process.memory());
        }
    }
    let cpu = if cpu_n == 0 {
        f64::NAN
    } else {
        cpu_sum / f64::from(cpu_n)
    };
    (cpu, rss_max as f64 / (1024.0 * 1024.0))
}

async fn direct_task(app: App, service: Arc<UserService>, window: Window) -> TaskStats {
    let mut stats = TaskStats::new();
    loop {
        let input = SearchUserInput {
            name: "Long".to_owned(),
        };
        let start = Instant::now();
        let output = match app {
            App::Raw => raw_search(&service, input).await,
            App::Framework => framework_search(input, Arc::clone(&service)).await,
        };
        black_box(output);
        if !stats.record(window, start, true) {
            return stats;
        }
        // Let other tasks run, as a request would.
        tokio::task::yield_now().await;
    }
}

fn request(i: usize) -> Request<Body> {
    if i.is_multiple_of(2) {
        Request::get("/api/users/search?name=Long")
            .body(Body::empty())
            .unwrap()
    } else {
        Request::post("/api/users/search")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"name":"Long"}"#))
            .unwrap()
    }
}

async fn memory_task(router: axum::Router, task: usize, window: Window) -> TaskStats {
    let mut stats = TaskStats::new();
    let mut i = task;
    loop {
        i += 1;
        let start = Instant::now();
        let success = match router.clone().oneshot(request(i)).await {
            Ok(response) => {
                let ok = response.status() == StatusCode::OK;
                ok && to_bytes(response.into_body(), 65536)
                    .await
                    .is_ok_and(|b| !b.is_empty())
            }
            Err(_) => false,
        };
        if !stats.record(window, start, success) {
            return stats;
        }
    }
}

const GET_REQUEST: &[u8] = b"GET /api/users/search?name=Long HTTP/1.1\r\nHost: localhost\r\n\r\n";
const POST_REQUEST: &[u8] = b"POST /api/users/search HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 15\r\n\r\n{\"name\":\"Long\"}";

/// Reads one HTTP/1.1 response with `Content-Length`; returns the status code.
async fn read_response(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> std::io::Result<u16> {
    let invalid = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_owned());
    loop {
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            let head =
                std::str::from_utf8(&buffer[..end]).map_err(|_| invalid("non-UTF-8 head"))?;
            let status: u16 = head
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| invalid("status"))?;
            let length: usize = head
                .lines()
                .find_map(|l| {
                    let (name, value) = l.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().ok())?
                })
                .unwrap_or(0);
            let total = end + 4 + length;
            while buffer.len() < total {
                let mut chunk = [0u8; 4096];
                let n = stream.read(&mut chunk).await?;
                if n == 0 {
                    return Err(invalid("connection closed mid-body"));
                }
                buffer.extend_from_slice(&chunk[..n]);
            }
            buffer.drain(..total);
            return Ok(status);
        }
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(invalid("connection closed"));
        }
        buffer.extend_from_slice(&chunk[..n]);
    }
}

async fn tcp_task(port: u16, task: usize, window: Window) -> TaskStats {
    let mut stats = TaskStats::new();
    let mut i = task;
    let mut buffer = Vec::with_capacity(8192);
    let mut stream: Option<TcpStream> = None;
    loop {
        if stream.is_none() {
            match TcpStream::connect(("127.0.0.1", port)).await {
                Ok(s) => {
                    let _ = s.set_nodelay(true);
                    stream = Some(s);
                    buffer.clear();
                }
                Err(_) => {
                    if !stats.record(window, Instant::now(), false) {
                        return stats;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    continue;
                }
            }
        }
        let Some(connection) = stream.as_mut() else {
            continue;
        };
        i += 1;
        let payload = if i.is_multiple_of(2) {
            GET_REQUEST
        } else {
            POST_REQUEST
        };
        let start = Instant::now();
        let result = match connection.write_all(payload).await {
            Ok(()) => read_response(connection, &mut buffer).await,
            Err(e) => Err(e),
        };
        let success = matches!(result, Ok(200));
        if result.is_err() {
            stream = None;
        }
        if !stats.record(window, start, success) {
            return stats;
        }
    }
}

// ---------- report ----------

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    match values.len() {
        0 => f64::NAN,
        n if n % 2 == 1 => values[n / 2],
        n => (values[n / 2 - 1] + values[n / 2]) / 2.0,
    }
}

fn lock_versions() -> String {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock"))
        .unwrap_or_default();
    let mut versions = Vec::new();
    let mut lines = lock.lines();
    while let Some(line) = lines.next() {
        if let Some(name) = line
            .strip_prefix("name = \"")
            .and_then(|n| n.strip_suffix('"'))
            && ["axum", "hyper", "tokio", "tower", "serde_json", "matchit"].contains(&name)
            && let Some(version) = lines
                .next()
                .and_then(|v| v.strip_prefix("version = \""))
                .and_then(|v| v.strip_suffix('"'))
        {
            versions.push(format!("{name} {version}"));
        }
    }
    versions.join(", ")
}

async fn render_report(config: &Config, samples: &[Sample], started: SystemTime) -> String {
    let system = System::new_all().ok();
    let cpu = system
        .as_ref()
        .and_then(|s| s.cpus().first().map(|c| c.brand().trim().to_owned()))
        .unwrap_or_default();
    let logical = system.as_ref().map(|s| s.cpus().len()).unwrap_or(0);
    let memory_gb = system
        .as_ref()
        .map(|s| s.total_memory() as f64 / 1e9)
        .unwrap_or(f64::NAN);
    let rustc = Command::new("rustc")
        .arg("--version")
        .output()
        .await
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let unix = started
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut out = String::new();
    let _ = writeln!(out, "# Benchmark report: raw Axum vs framework\n");
    let _ = writeln!(
        out,
        "Generated by `cargo run -p benchmarks --release -- run` (started at Unix time {unix}).\n"
    );
    let _ = writeln!(out, "## Environment\n");
    let _ = writeln!(out, "| | |\n|---|---|");
    let _ = writeln!(
        out,
        "| OS | {} |",
        System::long_os_version().unwrap_or_default()
    );
    let _ = writeln!(
        out,
        "| CPU | {cpu} ({logical} logical, {} physical cores) |",
        System::physical_core_count().unwrap_or(0)
    );
    let _ = writeln!(out, "| Memory | {memory_gb:.1} GB |");
    let _ = writeln!(out, "| Toolchain | {rustc} |");
    let _ = writeln!(
        out,
        "| Build | {} (workspace `[profile.release]`, identical for both apps) |",
        if cfg!(debug_assertions) {
            "DEBUG (not representative)"
        } else {
            "release"
        }
    );
    let _ = writeln!(out, "| Dependencies | {} |", lock_versions());
    let _ = writeln!(
        out,
        "| Method | warm-up {:.1} s, measurement {:.1} s, {} runs per cell, concurrency {:?} |",
        config.warmup.as_secs_f64(),
        config.measure.as_secs_f64(),
        config.runs,
        config.concurrency
    );
    let _ = writeln!(
        out,
        "| Workload | 50% `GET /api/users/search?name=Long`, 50% `POST` `{{\"name\":\"Long\"}}`; response `{{\"id\":100,\"name\":\"Long\"}}`; same DTOs and singleton service in both apps |\n"
    );
    let _ = writeln!(
        out,
        "Load generator and server share the machine. In `direct-handler` and `in-memory-router` modes CPU and RSS are of the \
         benchmark process itself (load generator included); in `tcp-http` mode they are of the separate server process. \
         CPU is the average over the measurement window in % of one logical core. Latency is measured per request by the client.\n"
    );

    let _ = writeln!(out, "## Summary (median of runs)\n");
    let _ = writeln!(
        out,
        "| Mode | Concurrency | raw-axum req/s | framework req/s | Throughput overhead | raw p50 / p99 (us) | framework p50 / p99 (us) | Errors (raw / framework) |"
    );
    let _ = writeln!(out, "|---|---:|---:|---:|---:|---:|---:|---:|");
    for &mode in &config.modes {
        for &c in &config.concurrency {
            let pick = |app: App| -> Vec<&Sample> {
                samples
                    .iter()
                    .filter(|s| s.mode == mode && s.app == app && s.concurrency == c)
                    .collect()
            };
            let (raw, fw) = (pick(App::Raw), pick(App::Framework));
            if raw.is_empty() || fw.is_empty() {
                continue;
            }
            let m = |v: &[&Sample], f: fn(&Sample) -> f64| median(v.iter().map(|s| f(s)).collect());
            let (raw_t, fw_t) = (m(&raw, |s| s.throughput), m(&fw, |s| s.throughput));
            let errors = |v: &[&Sample]| v.iter().map(|s| s.errors).sum::<u64>();
            let _ = writeln!(
                out,
                "| {} | {c} | {raw_t:.0} | {fw_t:.0} | {:+.1}% | {:.2} / {:.2} | {:.2} / {:.2} | {} / {} |",
                mode.name(),
                (raw_t - fw_t) / raw_t * 100.0,
                m(&raw, |s| s.p50_us),
                m(&raw, |s| s.p99_us),
                m(&fw, |s| s.p50_us),
                m(&fw, |s| s.p99_us),
                errors(&raw),
                errors(&fw)
            );
        }
    }
    let _ = writeln!(
        out,
        "\nThroughput overhead = (raw − framework) / raw; positive means the framework is slower.\n"
    );

    let _ = writeln!(out, "## All runs\n");
    let _ = writeln!(
        out,
        "| Mode | App | Concurrency | Run | Requests | Errors | Error rate | req/s | p50 (us) | p95 (us) | p99 (us) | CPU (% of 1 core) | Peak RSS (MiB) |"
    );
    let _ = writeln!(
        out,
        "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
    );
    for s in samples {
        let rate = if s.ok + s.errors == 0 {
            0.0
        } else {
            s.errors as f64 / (s.ok + s.errors) as f64 * 100.0
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {:.3}% | {:.0} | {:.2} | {:.2} | {:.2} | {:.0} | {:.1} |",
            s.mode.name(),
            s.app.name(),
            s.concurrency,
            s.run,
            s.ok,
            s.errors,
            rate,
            s.throughput,
            s.p50_us,
            s.p95_us,
            s.p99_us,
            s.cpu_pct,
            s.rss_mb
        );
    }
    out
}
