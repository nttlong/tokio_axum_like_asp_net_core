use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use benchmarks::{
    SearchController, SearchUserInput, UserLookup, UserSearch, UserSearchBoxed, UserService,
    framework_controller, framework_router, framework_server, raw_router, raw_search,
};
use hdrhistogram::Histogram;
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use std::fmt::Write as _;
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tower::ServiceExt;

mod security_report;

#[global_allocator]
static GLOBAL: &StatsAlloc<std::alloc::System> = &INSTRUMENTED_SYSTEM;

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
        "security" => security_report::run(config.runs, &config.out).await,
        "micro" => {
            let micro = micro_benchmarks(config.runs).await;
            let mut out = String::new();
            render_micro(&mut out, &micro);
            print!("{out}");
        }
        other => {
            eprintln!(
                "unknown command `{other}`; use `run`, `micro`, `security` or `serve raw|framework`"
            );
            std::process::exit(2);
        }
    }
}

async fn serve(app: Option<&str>) {
    let router = match app {
        Some("raw") => raw_router(),
        Some("framework") => framework_router().await,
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
    let micro = micro_benchmarks(config.runs).await;
    let report = render_report(&config, &samples, &micro, started).await;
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
        App::Framework => framework_router().await,
    };
    let service = Arc::new(UserService);
    let controller = framework_controller();
    let tasks: Vec<_> = (0..concurrency)
        .map(|task| {
            let router = router.clone();
            let service = Arc::clone(&service);
            let controller = Arc::clone(&controller);
            tokio::spawn(async move {
                match mode {
                    Mode::Direct => direct_task(app, service, controller, window).await,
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

async fn direct_task(
    app: App,
    service: Arc<UserService>,
    controller: Arc<SearchController>,
    window: Window,
) -> TaskStats {
    let mut stats = TaskStats::new();
    loop {
        let input = SearchUserInput {
            name: "Long".to_owned(),
        };
        let start = Instant::now();
        let output = match app {
            App::Raw => raw_search(&service, input).await,
            App::Framework => controller.search(input).await,
        };
        black_box(output);
        if !stats.record(window, start, true) {
            return stats;
        }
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

async fn render_report(
    config: &Config,
    samples: &[Sample],
    micro: &Micro,
    started: SystemTime,
) -> String {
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

    let _ = writeln!(
        out,
        "Baselines: raw Axum and this framework (startup DI, one controller instance per application). The request-scoped controller baseline of the superseded design is not included: that implementation was replaced and no longer exists in this workspace, so it cannot be measured with identical settings.\n"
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

    render_micro(&mut out, micro);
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

struct Micro {
    allocations: Vec<AllocRow>,
    dispatch: Vec<DispatchRow>,
    startup: Vec<StartupRow>,
    instrumentation: Instrumentation,
}

struct AllocRow {
    mode: Mode,
    app: App,
    allocations: f64,
    bytes: f64,
}

struct DispatchRow {
    name: &'static str,
    runs_ns: Vec<f64>,
    allocations: f64,
}

struct StartupRow {
    name: &'static str,
    p50_us: f64,
    p95_us: f64,
    max_us: f64,
    allocations: f64,
}

struct Instrumentation {
    requests: u64,
    constructions_before: u64,
    constructions_after: u64,
    resolutions_before: u64,
    resolutions_after: u64,
    config_reads_before: u64,
    config_reads_after: u64,
}

const ALLOC_OPS: usize = 20_000;
const DISPATCH_OPS: usize = 2_000_000;
const STARTUP_BUILDS: usize = 300;

fn input() -> SearchUserInput {
    SearchUserInput {
        name: "Long".to_owned(),
    }
}

async fn allocations_per_op<F, Fut>(mut op: F) -> (f64, f64)
where
    F: FnMut(usize) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    for i in 0..1_000 {
        op(i).await;
    }
    let region = Region::new(GLOBAL);
    for i in 0..ALLOC_OPS {
        op(i).await;
    }
    let change = region.change();
    (
        change.allocations as f64 / ALLOC_OPS as f64,
        change.bytes_allocated as f64 / ALLOC_OPS as f64,
    )
}

async fn memory_request(router: &axum::Router, i: usize) {
    let response = router
        .clone()
        .oneshot(request(i))
        .await
        .expect("infallible");
    assert_eq!(response.status(), StatusCode::OK);
    black_box(to_bytes(response.into_body(), 65536).await.expect("body"));
}

async fn measure_allocations() -> Vec<AllocRow> {
    let service = Arc::new(UserService);
    let controller = framework_controller();
    let raw = raw_router();
    let framework = framework_router().await;
    let mut rows = Vec::new();
    let (a, b) = allocations_per_op(|_| {
        let service = Arc::clone(&service);
        async move {
            black_box(raw_search(&service, input()).await);
        }
    })
    .await;
    rows.push(AllocRow {
        mode: Mode::Direct,
        app: App::Raw,
        allocations: a,
        bytes: b,
    });
    let (a, b) = allocations_per_op(|_| {
        let controller = Arc::clone(&controller);
        async move {
            black_box(controller.search(input()).await);
        }
    })
    .await;
    rows.push(AllocRow {
        mode: Mode::Direct,
        app: App::Framework,
        allocations: a,
        bytes: b,
    });
    let (a, b) = allocations_per_op(|i| {
        let raw = raw.clone();
        async move { memory_request(&raw, i).await }
    })
    .await;
    rows.push(AllocRow {
        mode: Mode::Memory,
        app: App::Raw,
        allocations: a,
        bytes: b,
    });
    let (a, b) = allocations_per_op(|i| {
        let framework = framework.clone();
        async move { memory_request(&framework, i).await }
    })
    .await;
    rows.push(AllocRow {
        mode: Mode::Memory,
        app: App::Framework,
        allocations: a,
        bytes: b,
    });
    rows
}

async fn time_dispatch<F, Fut>(mut op: F) -> (f64, f64)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    for _ in 0..10_000 {
        op().await;
    }
    let region = Region::new(GLOBAL);
    let start = Instant::now();
    for _ in 0..DISPATCH_OPS {
        op().await;
    }
    let elapsed = start.elapsed();
    let allocations = region.change().allocations as f64 / DISPATCH_OPS as f64;
    (elapsed.as_nanos() as f64 / DISPATCH_OPS as f64, allocations)
}

async fn measure_dispatch(runs: usize) -> Vec<DispatchRow> {
    let concrete = Arc::new(UserService);
    let as_async_trait: Arc<dyn UserSearch> = concrete.clone();
    let as_boxed: Arc<dyn UserSearchBoxed> = concrete.clone();
    let as_sync_dyn: Arc<dyn UserLookup> = concrete.clone();
    let mut rows: Vec<DispatchRow> = [
        "concrete async call (static dispatch)",
        "dyn trait via async_trait (boxed future)",
        "dyn trait with hand-written BoxFuture",
        "concrete sync call",
        "dyn trait sync call (vtable only)",
    ]
    .into_iter()
    .map(|name| DispatchRow {
        name,
        runs_ns: Vec::new(),
        allocations: 0.0,
    })
    .collect();
    for _ in 0..runs {
        let results = [
            time_dispatch(|| async {
                black_box(black_box(&concrete).search(input()).await);
            })
            .await,
            time_dispatch(|| async {
                black_box(black_box(&as_async_trait).search(input()).await);
            })
            .await,
            time_dispatch(|| async {
                black_box(black_box(&as_boxed).search_boxed(input()).await);
            })
            .await,
            time_dispatch(|| async {
                black_box(UserLookup::lookup(black_box(&*concrete), input()));
            })
            .await,
            time_dispatch(|| async {
                black_box(black_box(&as_sync_dyn).lookup(input()));
            })
            .await,
        ];
        for (row, (ns, allocations)) in rows.iter_mut().zip(results) {
            row.runs_ns.push(ns);
            row.allocations = allocations;
        }
    }
    rows
}

async fn time_startup<F, Fut>(name: &'static str, mut build: F) -> StartupRow
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = axum::Router>,
{
    let mut micros = Vec::with_capacity(STARTUP_BUILDS);
    let region = Region::new(GLOBAL);
    for _ in 0..STARTUP_BUILDS {
        let start = Instant::now();
        let router = build().await;
        micros.push(start.elapsed().as_nanos() as f64 / 1000.0);
        drop(black_box(router));
    }
    let allocations = region.change().allocations as f64 / STARTUP_BUILDS as f64;
    micros.sort_by(f64::total_cmp);
    StartupRow {
        name,
        p50_us: micros[micros.len() / 2],
        p95_us: micros[micros.len() * 95 / 100],
        max_us: *micros.last().unwrap(),
        allocations,
    }
}

async fn measure_startup() -> Vec<StartupRow> {
    vec![
        time_startup("raw Axum router", || async { raw_router() }).await,
        time_startup(
            "framework: build_router() (DI graph + controllers)",
            || async { framework_server().build_router().await.expect("build") },
        )
        .await,
    ]
}

async fn measure_instrumentation() -> Instrumentation {
    let app = framework_server().build().await.expect("build");
    let router = app.router();
    let before = app.graph().stats();
    let reads = app.config().reads();
    let requests = 10_000;
    for i in 0..requests {
        memory_request(&router, i).await;
    }
    let after = app.graph().stats();
    let result = Instrumentation {
        requests: requests as u64,
        constructions_before: before.constructions,
        constructions_after: after.constructions,
        resolutions_before: before.resolutions,
        resolutions_after: after.resolutions,
        config_reads_before: reads,
        config_reads_after: app.config().reads(),
    };
    let _ = app.shutdown().await;
    result
}

async fn micro_benchmarks(runs: usize) -> Micro {
    eprintln!("micro: allocations per operation");
    let allocations = measure_allocations().await;
    eprintln!("micro: dispatch");
    let dispatch = measure_dispatch(runs).await;
    eprintln!("micro: startup");
    let startup = measure_startup().await;
    eprintln!("micro: request-path instrumentation");
    let instrumentation = measure_instrumentation().await;
    Micro {
        allocations,
        dispatch,
        startup,
        instrumentation,
    }
}

fn render_micro(out: &mut String, micro: &Micro) {
    let _ = writeln!(
        out,
        "## Allocations per request (single task, {ALLOC_OPS} operations after 1000 warm-up)\n"
    );
    let _ = writeln!(
        out,
        "Counted with a global counting allocator (`stats_alloc`) in this process; includes the load generator's own request construction and body collection in `in-memory-router` mode, identically for both apps. Not measured for `tcp-http` (separate server process).\n"
    );
    let _ = writeln!(
        out,
        "| Mode | App | Allocations / request | Bytes / request |\n|---|---|---:|---:|"
    );
    for row in &micro.allocations {
        let _ = writeln!(
            out,
            "| {} | {} | {:.2} | {:.0} |",
            row.mode.name(),
            row.app.name(),
            row.allocations,
            row.bytes
        );
    }
    let _ = writeln!(
        out,
        "\n## Concrete vs trait-object dispatch ({DISPATCH_OPS} calls per run)\n"
    );
    let _ = writeln!(
        out,
        "Each call builds the same input DTO (one `String` allocation) and awaits the same business method on the current task. Lower is better.\n"
    );
    let _ = writeln!(
        out,
        "| Call | ns / call (median) | ns / call (all runs) | Allocations / call |\n|---|---:|---|---:|"
    );
    for row in &micro.dispatch {
        let runs: Vec<String> = row.runs_ns.iter().map(|v| format!("{v:.1}")).collect();
        let _ = writeln!(
            out,
            "| {} | {:.1} | {} | {:.2} |",
            row.name,
            median(row.runs_ns.clone()),
            runs.join(", "),
            row.allocations
        );
    }
    let _ = writeln!(out, "\n## Startup ({STARTUP_BUILDS} builds each)\n");
    let _ = writeln!(
        out,
        "| Build | p50 (us) | p95 (us) | max (us) | Allocations / build |\n|---|---:|---:|---:|---:|"
    );
    for row in &micro.startup {
        let _ = writeln!(
            out,
            "| {} | {:.1} | {:.1} | {:.1} | {:.0} |",
            row.name, row.p50_us, row.p95_us, row.max_us, row.allocations
        );
    }
    let i = &micro.instrumentation;
    let _ = writeln!(
        out,
        "\n## Request-path instrumentation ({} in-memory requests after startup)\n",
        i.requests
    );
    let _ = writeln!(
        out,
        "| Counter | Before | After | Delta |\n|---|---:|---:|---:|"
    );
    for (name, before, after) in [
        (
            "DI singleton constructions",
            i.constructions_before,
            i.constructions_after,
        ),
        ("DI resolutions", i.resolutions_before, i.resolutions_after),
        (
            "Configuration reads",
            i.config_reads_before,
            i.config_reads_after,
        ),
    ] {
        let _ = writeln!(out, "| {name} | {before} | {after} | {} |", after - before);
    }
    let _ = writeln!(out);
}
