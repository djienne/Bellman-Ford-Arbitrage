use anyhow::{bail, Context, Result};
use bellman_arb::{
    config::Config,
    engine::{Diagnostic, Engine, Input, InputKind},
    hyperliquid::{self, Clock},
    journal::{self, Journal, Manifest, Record},
};
use serde_json::json;
use std::{
    io::BufReader,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

/// Main-loop iterations, watched by the hang watchdog while a run loop is armed.
static LOOPS: AtomicU64 = AtomicU64::new(0);
static ARMED: AtomicBool = AtomicBool::new(false);

fn option(args: &[String], key: &str) -> Option<String> {
    args.windows(2).find(|x| x[0] == key).map(|x| x[1].clone())
}
async fn shutdown() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler");
        tokio::select! {_=tokio::signal::ctrl_c()=>{},_=term.recv()=>{}}
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let continuous = args.first().map(String::as_str).unwrap_or("run") == "run"
        && option(&args, "--duration").is_none();
    let root = PathBuf::from(option(&args, "--runs").unwrap_or_else(|| "runs".into()));
    // Hang watchdog. The run loop ticks every 50 ms, so five minutes without an iteration
    // is a hang: exit and let Docker restart from status.json. Iterations, not clocks, so
    // a host sleep cannot trigger it. Startup is not covered (discovery retries forever).
    std::thread::spawn(|| {
        let (mut seen, mut idle) = (0, 0);
        loop {
            std::thread::sleep(Duration::from_secs(60));
            let n = LOOPS.load(Relaxed);
            idle = if ARMED.load(Relaxed) && n == seen { idle + 1 } else { 0 };
            seen = n;
            if idle >= 5 {
                eprintln!("main loop stalled for 5 minutes; exiting for a restart");
                std::process::exit(1);
            }
        }
    });
    // Failures retry with backoff; only the storage limit blocks until an operator acts.
    let mut backoff = 60;
    loop {
        let started = Instant::now();
        let result = execute(&args).await;
        ARMED.store(false, Relaxed);
        let error = match result {
            Err(e) if continuous => e,
            result => return result,
        };
        let reason = format!("{error:#}");
        let limit = root.join("RECORDING_LIMIT_REACHED").exists();
        if started.elapsed() >= Duration::from_secs(3600) {
            backoff = 60;
        }
        if limit {
            eprintln!("BLOCKED: {reason}. Preserve recordings, resolve the cause, then restart this service.");
        } else {
            eprintln!("Run failed: {reason}. Retrying in {backoff}s.");
        }
        let _ = std::fs::create_dir_all(&root);
        if let Err(e) = journal::write_json(
            &root.join("blocked.json"),
            &json!({"state":if limit {"blocked"} else {"retrying"},"reason":reason,"retry_in_s":(!limit).then_some(backoff),"utc_ns":hyperliquid::utc_ns()}),
        ) {
            eprintln!("Cannot persist blocked status: {e:#}");
        }
        // At the storage limit only shutdown is awaited.
        tokio::select! { _=shutdown()=>return Ok(()), _=tokio::time::sleep(Duration::from_secs(backoff)), if !limit=>{} }
        backoff = (backoff * 2).min(1800);
    }
}
async fn execute(args: &[String]) -> Result<()> {
    let command = args.first().map(String::as_str).unwrap_or("run");
    if command == "live" {
        #[cfg(feature = "live")]
        return bellman_arb::live::run(&args[1..]).await;
        #[cfg(not(feature = "live"))]
        bail!("live commands require an explicit build with --features live");
    }
    let local = args.iter().any(|s| s == "--local-timing");
    let stress = args.iter().any(|s| s == "--surviving-depth-pct");
    anyhow::ensure!(!stress || (local && command == "replay"), "depth stress requires replay --local-timing");
    let pct = if stress { option(args, "--surviving-depth-pct").context("missing depth percentage")?.parse::<u8>()? } else { 100 };
    let profile = local.then(|| bellman_arb::config::LocalTiming::measured(pct));
    if command == "replay" {
        let dir = args.get(1).context(
            "usage: bellman-arb replay RUN_DIRECTORY [--latency-ms 100,250,500] [--verify]",
        )?;
        let latency_ms = option(args, "--latency-ms")
            .map(|s| {
                s.split(',')
                    .map(str::parse)
                    .collect::<std::result::Result<Vec<u64>, _>>()
            })
            .transpose()?;
        let verify = args.iter().any(|s| s == "--verify");
        let execution_model = option(args, "--execution-model")
            .map(|s| s.parse::<u32>())
            .transpose()?;
        anyhow::ensure!(
            !args.iter().any(|a| a == "--execution-model") || execution_model.is_some(),
            "execution model requires 3 through 11"
        );
        anyhow::ensure!(
            !args.iter().any(|a| a == "--new-paper-epoch"),
            "new epoch is run-only"
        );
        let quote_age_ms = option(args, "--quote-age-ms")
            .map(|s| s.parse())
            .transpose()?;
        let depth_age_ms = option(args, "--depth-age-ms")
            .map(|s| s.parse())
            .transpose()?;
        let diagnostic = option(args, "--force-route")
            .map(|route| -> Result<Diagnostic> {
                Ok(Diagnostic {
                    route,
                    amount: bellman_arb::config::dec(
                        &option(args, "--force-amount-usdc")
                            .context("forced route requires --force-amount-usdc")?,
                    )?,
                    after_ns: option(args, "--force-after-ns")
                        .map(|v| v.parse())
                        .transpose()?
                        .unwrap_or(0),
                })
            })
            .transpose()?;
        anyhow::ensure!(
            diagnostic.is_some()
                || (option(args, "--force-amount-usdc").is_none()
                    && option(args, "--force-after-ns").is_none()),
            "force options require a route"
        );
        let options = journal::ReplayOptions {
            verify,
            latency_ms,
            quote_age_ms,
            depth_age_ms,
            diagnostic,
            execution_model,
            local_timing: profile,
        };
        let alternative = options.is_counterfactual();
        let engine = journal::replay_with_options(Path::new(dir), options)?;
        let mut report = engine.report();
        if alternative {
            report["additional_timer_processing_assumption_ns"] = 0.into();
            report["counterfactual"] = true.into();
            report["execution_performance_included"] = false.into();
        }
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    if command == "compact" {
        // Run with the screener stopped: it compresses closed segments in place.
        return journal::compact(Path::new(args.get(1).map(String::as_str).unwrap_or("runs")));
    }
    anyhow::ensure!(
        matches!(command, "run" | "discover"),
        "commands: discover, run, replay, compact, live (requires the live build feature)"
    );
    anyhow::ensure!(
        !args.iter().any(|a| a.starts_with("--force-")),
        "forced entry is replay-only"
    );
    let root = PathBuf::from(option(args, "--runs").unwrap_or_else(|| "runs".into()));
    let new_epoch = option(args, "--new-paper-epoch");
    anyhow::ensure!(
        !args.iter().any(|a| a == "--new-paper-epoch") || new_epoch.is_some(),
        "new epoch requires an ID"
    );
    anyhow::ensure!(
        !args.iter().any(|a| a == "--execution-model") && (command == "run" || new_epoch.is_none()),
        "execution model override is replay-only; new epoch is run-only"
    );
    if command == "run" && root.join("RECORDING_LIMIT_REACHED").exists() {
        bail!("recording limit marker present; resolve storage explicitly");
    }
    let mut cfg = Config::load(Path::new(
        &option(&args, "--config").unwrap_or_else(|| "config.toml".into()),
    ))?;
    if local { cfg.local_timing = profile; }
    cfg.validate()?;
    let force = option(args, "--reconnect-after")
        .map(|s| s.parse::<u64>())
        .transpose()?;
    let duration = option(args, "--duration")
        .map(|s| s.parse::<u64>())
        .transpose()?;
    let mut reconcile = option(args, "--reconcile-dust")
        .map(|s| s.parse::<u64>())
        .transpose()?;
    anyhow::ensure!(
        reconcile
            .is_none_or(|l| cfg.latency_ms.contains(&l)
                && cfg.dust_limit_usdc > rust_decimal::Decimal::ZERO),
        "reconciliation requires a configured scenario and enabled dust policy"
    );
    let prior_dir = if command == "run" {
        journal::latest(&root)?
    } else {
        None
    };
    let prior = prior_dir
        .as_ref()
        .map(|p| journal::recover(p))
        .transpose()?;
    let prior_manifest: Option<Manifest> = prior_dir
        .as_ref()
        .map(|p| -> Result<_> {
            Ok(serde_json::from_reader(BufReader::new(std::fs::File::open(
                p.join("manifest.json"),
            )?))?)
        })
        .transpose()?;
    let (epoch, predecessor, fresh_epoch) =
        journal::paper_epoch(&root, prior_dir.as_deref(), new_epoch.as_deref())?;
    anyhow::ensure!(
        !fresh_epoch || reconcile.is_none(),
        "new epoch cannot reconcile a predecessor account"
    );
    anyhow::ensure!(fresh_epoch || prior_manifest.as_ref().is_none_or(|m| m.config.local_timing == cfg.local_timing),
        "changing the local timing profile requires a new paper epoch");
    // A reboot may bring Docker up before DNS/networking. Transient public-API
    // failures retry here; any other error falls to the retry loop in `main`.
    let mut discovery_backoff = 1;
    let (u, raw) = loop {
        match hyperliquid::discover(&cfg).await {
            Ok(found) => break found,
            Err(e)
                if command == "run"
                    && e.downcast_ref::<reqwest::Error>().is_some_and(|r| {
                        r.is_timeout()
                            || r.is_connect()
                            || r.status()
                                .is_some_and(|s| s.is_server_error() || s.as_u16() == 429)
                    }) =>
            {
                eprintln!("Public metadata unavailable; retry in {discovery_backoff}s: {e}");
                tokio::select! { _=shutdown()=>return Ok(()), _=tokio::time::sleep(std::time::Duration::from_secs(discovery_backoff))=>{} }
                discovery_backoff = (discovery_backoff * 2).min(30);
            }
            Err(e) => return Err(e),
        }
    };
    if command == "discover" {
        let e = Engine::new(cfg, u, None)?;
        let coins = e.selected_coins();
        println!(
            "{}",
            serde_json::to_string_pretty(
                &json!({"tokens":e.universe.tokens.len(),"listed_markets":e.universe.markets.len(),"selected_coins":coins,"cycle_count":e.routes.len(),"cycles":e.routes.iter().map(|r|json!({"id":r.id,"name":r.name})).collect::<Vec<_>>(),"market_fees":e.universe.markets.iter().filter(|m|coins.contains(&m.coin)).collect::<Vec<_>>()})
            )?
        );
        return Ok(());
    }
    if command != "run" {
        bail!("commands: discover, run, replay, live (requires the live build feature)")
    }
    let mut accounts = None;
    if let Some((old, mut saved)) = prior.filter(|_| !fresh_epoch) {
        if prior_manifest.as_ref().is_some_and(|m| m.format < 5) {
            let final_report: serde_json::Value = serde_json::from_reader(BufReader::new(std::fs::File::open(
                prior_dir.as_ref().unwrap().join("final.json"),
            )?))?;
            anyhow::ensure!(
                final_report["recording_complete"] == true,
                "model upgrade requires a clean durable predecessor checkpoint"
            );
        }
        for a in &mut saved {
            a.remap(&old, &u)?;
            a.settle_interrupted(&u)?; // Model 10 (below): never pause on the restart gap.
            a.interrupt("restart recording gap");
            a.upgrade(
                prior_manifest.as_ref().unwrap().format,
                prior_manifest.as_ref().map(|m| m.run_id.clone()),
                u.usdc,
            );
        }
        accounts = Some(saved);
    }
    let created = hyperliquid::utc_ns();
    let mut engine = Engine::new(cfg.clone(), u.clone(), accounts)?;
    engine.model_version = 11;
    let coins = engine.selected_coins();
    // The same market cleanup sells on (T/USDC), and it must be subscribed.
    let sellable = |t: u32| {
        bellman_arb::quantity::direct_sell(t, &u).is_some_and(|e| coins.contains(&u.markets[e.market].coin))
    };
    for a in &mut engine.accounts {
        a.upgrade(5, None, u.usdc);
        a.write_off_unsellable(&sellable, &u);
    }
    engine.paper_epoch = epoch.clone();
    engine.predecessor_run_id = predecessor.clone();
    let manifest = Manifest {
        format: engine.model_version + 1,
        observer_only: false,
        run_id: format!("run-{created}"),
        created_utc_ns: created,
        config: cfg.clone(),
        universe: u.clone(),
        initial_accounts: Some(engine.accounts.clone()),
        paper_epoch: epoch,
        predecessor_run_id: predecessor,
        source_version: std::fs::read_to_string("SOURCE_SHA256")
            .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into()),
        cpu_quota: std::fs::read_to_string("/sys/fs/cgroup/cpu.max")
            .unwrap_or_else(|_| "unavailable".into()),
        raw_metadata: Some(raw),
    };
    let run_id = manifest.run_id.clone();
    let journal = Journal::open(&root, manifest)?;
    if root.join("blocked.json").exists() {
        std::fs::remove_file(root.join("blocked.json"))?;
    }
    println!(
        "Public spot screener: {} markets, {} cycles; depth {} levels; paper arrival delays {:?} ms; {}",
        engine.selected_coins().len(),
        engine.routes.len(),
        if cfg.l2_fast { 5 } else { 20 },
        cfg.latency_ms,
        journal.dir.display()
    );
    let clock = Arc::new(Clock::new());
    let (reconnect, reconnect_rx) = mpsc::channel(1);
    let (tx, wire_rx) = mpsc::channel(cfg.channel_capacity);
    let (mut rx, mut pipeline) = bellman_arb::hot::launch(
        engine.universe.clone(),
        engine.routes.clone(),
        cfg.clone(),
        wire_rx,
        clock.clone(),
    );
    let mut task = tokio::spawn(hyperliquid::follow(
        engine.selected_coins(),
        cfg.clone(),
        tx,
        clock.clone(),
        reconnect_rx,
        force,
    ));
    let mut seq = 0;
    // The first iteration writes a summary, so every run has a status.json to recover from.
    let mut last_summary = None;
    let mut unsaved = false;
    let mut stop_reason = "shutdown".to_string();
    let mut failure = None;
    let signal = shutdown();
    tokio::pin!(signal);
    ARMED.store(true, Relaxed);
    loop {
        LOOPS.fetch_add(1, Relaxed);
        let deadline = engine.deadline();
        let batch = tokio::select! {
            biased;
            _=&mut signal=>{stop_reason="operator shutdown".into();break},
            result=&mut task=>{failure=Some(match result{Ok(Err(e))=>e,other=>anyhow::anyhow!("collector terminated: {other:?}")});break},
            result=&mut pipeline=>{failure=Some(match result{Ok(Err(e))=>e,other=>anyhow::anyhow!("hot pipeline terminated: {other:?}")});break},
            _=tokio::time::sleep_until(clock.deadline(deadline.unwrap_or(0))), if deadline.is_some()=>None,
            w=rx.recv()=>match w{Some(w)=>Some(w),None=>{failure=Some(anyhow::anyhow!("hot pipeline closed"));break}},
        };
        let now = clock.ns();
        if duration.is_some_and(|s| now >= s * 1_000_000_000) {
            stop_reason = "bounded run complete".into();
            break;
        }
        seq += 1;
        let (input, rates) = if let Some(batch) = batch {
            let w = batch.wire;
            (
                Input {
                    sequence: seq,
                    generation: w.generation,
                    receipt_ns: w.receipt_ns,
                    receipt_utc_ns: w.utc_ns,
                    process_ns: now,
                    hot_started_ns: batch.started_ns,
                    hot_done_ns: batch.done_ns,
                    event: w.event,
                },
                Some(batch.rates),
            )
        } else {
            (
                Input {
                    sequence: seq,
                    generation: engine.generation,
                    receipt_ns: now,
                    receipt_utc_ns: 0,
                    process_ns: now,
                    hot_started_ns: 0,
                    hot_done_ns: 0,
                    event: InputKind::Clock,
                },
                None,
            )
        };
        let was_connected = engine.connected;
        let mut events = match if let Some(rates) = rates {
            engine.step_hot(&input, &rates)
        } else {
            engine.step(&input)
        } {
            Ok(e) => e,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        let completed = clock.ns();
        if let Err(e) = engine.complete_step(&input, completed, &mut events) {
            failure = Some(e);
            break;
        }
        if matches!(input.event, InputKind::Frame { .. }) {
            engine
                .stats
                .receipt_to_decision
                .record(completed - input.receipt_ns);
            engine.stats.processing.record(completed - input.process_ns);
            if was_connected && !engine.connected {
                if let Err(e) = reconnect.try_send(input.generation) {
                    failure = Some(anyhow::anyhow!("reconnect control overflow/closed: {e}"));
                    break;
                }
            }
        }
        unsaved |= events.iter().any(bellman_arb::engine::execution_event);
        if let Err(e) = journal.record(Record {
            input,
            completed_ns: completed,
            events,
        }) {
            failure = Some(e);
            break;
        }
        if let Some(latency_ms) = reconcile.take() {
            seq += 1;
            let at = clock.ns();
            let request = Input {
                sequence: seq,
                generation: engine.generation,
                receipt_ns: at,
                receipt_utc_ns: 0,
                process_ns: at,
                hot_started_ns: 0,
                hot_done_ns: 0,
                event: InputKind::ReconcileDust { latency_ms },
            };
            let result = (|| -> Result<()> {
                let mut events = engine.step(&request)?;
                let completed_ns = clock.ns();
                engine.complete_step(&request, completed_ns, &mut events)?;
                journal.record(Record {
                    input: request,
                    completed_ns,
                    events,
                })
            })();
            if let Err(e) = result {
                failure = Some(e);
                break;
            }
        }
        // Unclean stops resume from status.json, so after an order or fill event it is rewritten
        // within 1 s (at most once a second during a burst), not only once a minute.
        if last_summary.is_none_or(|l| now - l >= if unsaved { 1_000_000_000 } else { 60_000_000_000 }) {
            unsaved = false;
            let report = engine.report();
            let latency_key = if cfg.local_timing.is_some() { "assumed_arrival_ms" } else { "latency_each_way_ms" };
            println!(
                "{}",
                json!({"elapsed_s":now/1_000_000_000,"books":engine.stats.accepted_books,"coverage":report["coverage"],"deadline_dispatch_lag":report["deadline_dispatch_lag"],"observable_routes":report["observable_routes"],"eligible_routes":report["size_eligible_routes"],"positive_episodes":report["positive_episodes"],"receipt_to_decision":report["receipt_to_decision"],"accounts":engine.accounts.iter().map(|a|json!({(latency_key):a.latency_ms,"balances":a.balances,"reserved":a.attempt.as_ref().map(|x|x.start),"completed":a.completed,"paused":a.paused,"entry_guard":a.entry_guard})).collect::<Vec<_>>()})
            );
            if let Err(e) = journal.summary(report) {
                failure = Some(e);
                break;
            }
            last_summary = Some(now);
        }
    }
    ARMED.store(false, Relaxed); // Finalization may wait on a slow journal; it is not a hang.
    task.abort();
    pipeline.abort();
    if let Some(e) = &failure {
        stop_reason = format!("incomplete: {e:#}");
    }
    seq += 1;
    let now = clock.ns();
    let stop = Input {
        sequence: seq,
        generation: engine.generation,
        receipt_ns: now,
        receipt_utc_ns: hyperliquid::utc_ns(),
        process_ns: now,
        hot_started_ns: 0,
        hot_done_ns: 0,
        event: InputKind::Stop {
            reason: stop_reason.clone(),
        },
    };
    let terminal = (|| -> Result<()> {
        let mut events = engine.step(&stop)?;
        let completed_ns = clock.ns();
        engine.complete_step(&stop, completed_ns, &mut events)?;
        events.push(journal::checkpoint(&run_id, &engine));
        journal.record(Record {
            input: stop,
            completed_ns,
            events,
        })
    })();
    if let Err(e) = terminal {
        failure.get_or_insert(e);
    }
    let mut report = engine.report();
    report["stop_reason"] = stop_reason.into();
    report["recording_complete"] = failure.is_none().into();
    report["recovery"] = journal::checkpoint(&run_id, &engine);
    let dir = journal.dir.clone();
    journal.finish(report)?;
    println!("Run saved: {}", dir.display());
    if let Some(e) = failure {
        return Err(e);
    }
    Ok(())
}
