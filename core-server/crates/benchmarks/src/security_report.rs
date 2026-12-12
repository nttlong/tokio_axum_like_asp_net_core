use crate::GLOBAL;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use benchmarks::security::{self, LOOKUP_TOKEN};
use hdrhistogram::Histogram;
use stats_alloc::Region;
use std::fmt::Write as _;
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::System;
use tower::ServiceExt;
use unvs::web::{Application, AuthenticationProvider, RequestContext};

const SEQUENTIAL_OPS: usize = 20_000;
const WARMUP_OPS: usize = 500;
const ALLOC_OPS: usize = 2_000;
const CONCURRENT_TASKS: usize = 64;
const CONCURRENT_WINDOW: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    Router,
    Provider,
}

struct Scenario {
    name: &'static str,
    layer: Layer,
    what: &'static str,
    app: Arc<Application>,
    uri: &'static str,
    token: Option<String>,
    expected: StatusCode,
    ops: usize,
}

struct Row {
    name: &'static str,
    layer: Layer,
    what: &'static str,
    p50_us: f64,
    p99_us: f64,
    sequential_rps: f64,
    concurrent_rps: Option<f64>,
    allocations: f64,
    bytes: f64,
}

fn request(uri: &str, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::get(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder.body(Body::empty()).expect("request")
}

async fn once(
    scenario: &Scenario,
    router: &axum::Router,
    provider: &Arc<dyn AuthenticationProvider>,
) {
    match scenario.layer {
        Layer::Router => {
            let Ok(response) = router
                .clone()
                .oneshot(request(scenario.uri, scenario.token.as_deref()))
                .await;
            assert_eq!(response.status(), scenario.expected, "{}", scenario.name);
            black_box(to_bytes(response.into_body(), 65_536).await.expect("body"));
        }
        Layer::Provider => {
            let context = RequestContext::builder()
                .header(
                    "authorization",
                    format!("Bearer {}", scenario.token.as_deref().unwrap_or_default()),
                )
                .build()
                .expect("context");
            let identity = provider.authenticate(&context).await.expect(scenario.name);
            black_box(identity);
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

async fn measure(scenario: &Scenario, runs: usize) -> Row {
    let router = scenario.app.router();
    let provider = scenario
        .app
        .graph()
        .get::<dyn AuthenticationProvider>()
        .expect("authentication provider");
    for _ in 0..WARMUP_OPS.min(scenario.ops) {
        once(scenario, &router, &provider).await;
    }
    let region = Region::new(GLOBAL);
    for _ in 0..ALLOC_OPS.min(scenario.ops) {
        once(scenario, &router, &provider).await;
    }
    let change = region.change();
    let alloc_ops = ALLOC_OPS.min(scenario.ops) as f64;

    let mut p50 = Vec::new();
    let mut p99 = Vec::new();
    let mut sequential = Vec::new();
    let mut concurrent = Vec::new();
    for _ in 0..runs {
        let mut histogram = Histogram::<u64>::new(3).expect("histogram");
        let started = Instant::now();
        for _ in 0..scenario.ops {
            let begin = Instant::now();
            once(scenario, &router, &provider).await;
            let _ = histogram.record(begin.elapsed().as_nanos() as u64);
        }
        let elapsed = started.elapsed().as_secs_f64();
        p50.push(histogram.value_at_quantile(0.5) as f64 / 1000.0);
        p99.push(histogram.value_at_quantile(0.99) as f64 / 1000.0);
        sequential.push(scenario.ops as f64 / elapsed);
        if scenario.layer == Layer::Router {
            concurrent.push(concurrent_rps(scenario, &router).await);
        }
    }
    Row {
        name: scenario.name,
        layer: scenario.layer,
        what: scenario.what,
        p50_us: median(p50),
        p99_us: median(p99),
        sequential_rps: median(sequential),
        concurrent_rps: (!concurrent.is_empty()).then(|| median(concurrent)),
        allocations: change.allocations as f64 / alloc_ops,
        bytes: change.bytes_allocated as f64 / alloc_ops,
    }
}

async fn concurrent_rps(scenario: &Scenario, router: &axum::Router) -> f64 {
    let deadline = Instant::now() + CONCURRENT_WINDOW;
    let mut tasks = Vec::new();
    for _ in 0..CONCURRENT_TASKS {
        let router = router.clone();
        let uri = scenario.uri;
        let token = scenario.token.clone();
        let expected = scenario.expected;
        tasks.push(tokio::spawn(async move {
            let mut done = 0u64;
            while Instant::now() < deadline {
                let Ok(response) = router.clone().oneshot(request(uri, token.as_deref())).await;
                assert_eq!(response.status(), expected);
                black_box(to_bytes(response.into_body(), 65_536).await.expect("body"));
                done += 1;
            }
            done
        }));
    }
    let mut total = 0;
    for task in tasks {
        total += task.await.expect("task");
    }
    total as f64 / CONCURRENT_WINDOW.as_secs_f64()
}

pub async fn run(runs: usize, out: &str) {
    let started = SystemTime::now();
    let lookup = Arc::new(security::lookup_app().await.expect("lookup app"));

    let open = "/api/open/search?name=Long";
    let secure = "/api/secure/search?name=Long";
    let router =
        |name, what, app: &Arc<Application>, uri, token: Option<String>, expected, ops| Scenario {
            name,
            layer: Layer::Router,
            what,
            app: Arc::clone(app),
            uri,
            token,
            expected,
            ops,
        };
    let provider = |name, what, app: &Arc<Application>, token: String, ops| Scenario {
        name,
        layer: Layer::Provider,
        what,
        app: Arc::clone(app),
        uri: "",
        token: Some(token),
        expected: StatusCode::OK,
        ops,
    };
    let scenarios = vec![
        router(
            "unprotected route",
            "same handler, no policy",
            &lookup,
            open,
            None,
            StatusCode::OK,
            SEQUENTIAL_OPS,
        ),
        router(
            "protected: policy dispatch only",
            "auth policy + privilege check; in-memory token lookup",
            &lookup,
            secure,
            Some(LOOKUP_TOKEN.to_owned()),
            StatusCode::OK,
            SEQUENTIAL_OPS,
        ),
        router(
            "protected: rejected, no credentials",
            "401 problem response; handler not run",
            &lookup,
            secure,
            None,
            StatusCode::UNAUTHORIZED,
            SEQUENTIAL_OPS,
        ),
        provider(
            "provider only: token lookup",
            "AuthenticationProvider::authenticate, no router",
            &lookup,
            LOOKUP_TOKEN.to_owned(),
            SEQUENTIAL_OPS,
        ),
    ];
    let mut rows = Vec::new();
    for scenario in &scenarios {
        eprintln!("security: {}", scenario.name);
        rows.push(measure(scenario, runs).await);
    }
    let report = render(&rows, runs, started).await;
    let path = std::path::Path::new(out)
        .parent()
        .map(|p| p.join("security.md"))
        .unwrap_or_else(|| "security.md".into());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&path, &report).expect("write security report");
    print!("{report}");
    eprintln!("security report written to {}", path.display());
}

async fn render(rows: &[Row], runs: usize, started: SystemTime) -> String {
    let system = System::new_all().ok();
    let cpu = system
        .as_ref()
        .and_then(|s| s.cpus().first().map(|c| c.brand().trim().to_owned()))
        .unwrap_or_default();
    let rustc = tokio::process::Command::new("rustc")
        .arg("--version")
        .output()
        .await
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let unix = started
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Security benchmark: protected vs unprotected routes\n"
    );
    let _ = writeln!(
        out,
        "Generated by `cargo run -p benchmarks --release -- security` (started at Unix time {unix}).\n"
    );
    let _ = writeln!(out, "| | |\n|---|---|");
    let _ = writeln!(
        out,
        "| OS | {} |",
        System::long_os_version().unwrap_or_default()
    );
    let _ = writeln!(out, "| CPU | {cpu} |");
    let _ = writeln!(out, "| Toolchain | {rustc} |");
    let _ = writeln!(
        out,
        "| Method | in-memory production router (no TCP); {WARMUP_OPS} warm-up ops; {runs} runs, median shown; sequential: {SEQUENTIAL_OPS} ops on one task; concurrent: {CONCURRENT_TASKS} tasks for {} s; allocations counted over {ALLOC_OPS} ops |",
        CONCURRENT_WINDOW.as_secs()
    );
    let _ = writeln!(
        out,
        "| Workload | `GET /api/{{open,secure}}/search?name=Long` → `{{\"id\":100,\"name\":\"Long\"}}`; the secure route needs `users.read` (claims authorization provider) |\n"
    );
    let _ = writeln!(
        out,
        "The identity provider is a TLS mock on loopback in the same process, so the I/O rows measure local TLS + HTTP cost, not a remote network. Load generator and server share the machine. Latencies include the load generator's request construction.\n"
    );
    let _ = writeln!(out, "## Through the router\n");
    let _ = writeln!(
        out,
        "| Scenario | What it adds | p50 (µs) | p99 (µs) | 1 task req/s | {CONCURRENT_TASKS} tasks req/s | Allocations / req | Bytes / req |\n|---|---|---:|---:|---:|---:|---:|---:|"
    );
    for row in rows.iter().filter(|r| r.layer == Layer::Router) {
        let _ = writeln!(
            out,
            "| {} | {} | {:.1} | {:.1} | {:.0} | {} | {:.1} | {:.0} |",
            row.name,
            row.what,
            row.p50_us,
            row.p99_us,
            row.sequential_rps,
            row.concurrent_rps
                .map_or("-".to_owned(), |v| format!("{v:.0}")),
            row.allocations,
            row.bytes
        );
    }
    let _ = writeln!(out, "\n## Provider only (no router, no policy)\n");
    let _ = writeln!(
        out,
        "| Scenario | What it measures | p50 (µs) | p99 (µs) | calls/s | Allocations / call | Bytes / call |\n|---|---|---:|---:|---:|---:|---:|"
    );
    for row in rows.iter().filter(|r| r.layer == Layer::Provider) {
        let _ = writeln!(
            out,
            "| {} | {} | {:.1} | {:.1} | {:.0} | {:.1} | {:.0} |",
            row.name,
            row.what,
            row.p50_us,
            row.p99_us,
            row.sequential_rps,
            row.allocations,
            row.bytes
        );
    }
    let find = |name: &str| rows.iter().find(|r| r.name == name);
    if let (Some(open), Some(dispatch), Some(lookup)) = (
        find("unprotected route"),
        find("protected: policy dispatch only"),
        find("provider only: token lookup"),
    ) {
        let _ = writeln!(out, "\n## Decomposition (p50)\n");
        let _ = writeln!(
            out,
            "| Component | µs |\n|---|---:|\n| unprotected request | {:.1} |\n| framework policy dispatch + privilege check (protected − unprotected) | {:.1} |\n| of which the application's lookup provider | {:.1} |",
            open.p50_us,
            dispatch.p50_us - open.p50_us,
            lookup.p50_us
        );
    }
    let _ = writeln!(
        out,
        "No zero-overhead claim is made: protected routes allocate and cost more than unprotected ones; how credentials are verified is up to the application and is not measured here. Numbers are machine-specific; rerun the command to reproduce."
    );
    out
}
