use bellman_arb::{
    book::{self, Book},
    config::{dec, Config},
    engine::{Engine, Input, InputKind},
    journal::{self, Journal, Manifest, Record, ReplayOptions},
    market::{negative_cycle, Universe},
    quantity::{self, Shadow},
};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn config() -> Config {
    Config {
        taker_fee_bps: Decimal::ZERO,
        slippage_bps: Decimal::ZERO,
        amounts_usdc: vec![Decimal::from(100)],
        latency_ms: vec![250],
        quote_age_ms: 10_000,
        depth_age_ms: 10_000,
        ..Config::default()
    }
}

fn bbo(m: usize, bid: &str, bid_size: &str, ask: &str, ask_size: &str, time: u64) -> String {
    json!({"channel":"bbo","data":{"coin":format!("@{}",m+1),"time":time,
        "bbo":[{"px":bid,"sz":bid_size},{"px":ask,"sz":ask_size}]}})
    .to_string()
}

#[test]
fn recorded_bbo_failures_have_bounded_v4_outcomes() {
    let cfg = Config::default();
    let u = universe(&cfg);
    let buy = bellman_arb::market::Edge {
        market: 0,
        buy: true,
    };
    let mut book = Book::default();
    let mut shadow = Shadow::default();
    for (text, at) in [
        (raw(0, "88.299", "88.3", "11.33", 1790675378175), 1),
        (
            bbo(0, "88.299", "12.67", "88.483", "0.17", 1790675378503),
            286_000_000,
        ),
    ] {
        let up = book::parse(&text, &u, at, at).unwrap().unwrap();
        assert!(book.apply(&up));
        shadow.update(&up);
    }
    let order = quantity::Order {
        edge: buy,
        qty: dec("11.32").unwrap(),
        limit: dec("88.317").unwrap(),
        budget: Decimal::from(1000),
        source: None,
    };
    assert!(quantity::execute_model(&order, &book, &u, &cfg, 301_000_000, None, 3).is_err());
    let zero = quantity::execute_model(&order, &book, &u, &cfg, 301_000_000, Some(&mut shadow), 4)
        .unwrap();
    assert_eq!(zero.qty, Decimal::ZERO);
    assert_eq!(zero.source.unwrap().scope, "zero");

    let mut book = Book::default();
    let mut shadow = Shadow::default();
    for (text, at) in [
        (raw(0, "0.9994", "0.9999", "123084.58", 1790698552126), 1),
        (
            bbo(
                0,
                "0.9994",
                "39616.74",
                "0.9999",
                "122081.42",
                1790698552264,
            ),
            69_000_000,
        ),
    ] {
        let up = book::parse(&text, &u, at, at).unwrap().unwrap();
        assert!(book.apply(&up));
        shadow.update(&up);
    }
    let order = quantity::prepare_model(
        buy,
        Decimal::from(1000),
        &book,
        &u,
        &cfg,
        250_000_000,
        cfg.slippage_bps,
        4,
    )
    .unwrap();
    let fill = quantity::execute_model(&order, &book, &u, &cfg, 250_000_000, Some(&mut shadow), 4)
        .unwrap();
    assert_eq!(fill.qty, order.qty);
    assert_eq!(fill.gross, fill.received + fill.fee);
    assert_eq!(fill.source.as_ref().unwrap().scope, "top");
    let level = &book.bbo.as_ref().unwrap().levels[1][0];
    assert_eq!(shadow.available(buy, level), level.sz - fill.qty);
    assert_eq!(fill.source.unwrap().quantity_age_ns, 181_000_000);
}

#[test]
fn v4_side_validity_unknown_depth_and_zero_fill_are_conservative() {
    let cfg = Config::default();
    let u = universe(&cfg);
    for buy in [true, false] {
        let edge = bellman_arb::market::Edge { market: 0, buy };
        let mut book = Book::default();
        book.apply(
            &book::parse(&raw(0, "9.99", "10", "1000", 1), &u, 1, 1)
                .unwrap()
                .unwrap(),
        );
        let text = if buy {
            bbo(0, "9.98", "20", "10", "1000", 2)
        } else {
            bbo(0, "9.99", "1000", "10.01", "20", 2)
        };
        book.apply(&book::parse(&text, &u, 2, 2).unwrap().unwrap());
        assert!(book.depth(2, &cfg).is_err());
        assert_eq!(
            book.execution_side(buy, 2, &cfg, None, 4).unwrap().scope,
            "l2"
        );
        let changed = bbo(0, "9.99", "1", "10", "1", 3);
        book.apply(&book::parse(&changed, &u, 3, 3).unwrap().unwrap());
        assert_eq!(
            book.execution_side(buy, 3, &cfg, None, 4).unwrap().scope,
            "top"
        );
        let mut order = quantity::Order {
            edge,
            qty: Decimal::from(2),
            limit: if buy {
                dec("10.01").unwrap()
            } else {
                dec("9.98").unwrap()
            },
            budget: Decimal::from(100),
            source: None,
        };
        assert!(quantity::execute_model(&order, &book, &u, &cfg, 3, None, 4)
            .unwrap_err()
            .to_string()
            .contains("unknown_deeper"));
        // Model 6 books only the visible lot and flags the unseen remainder.
        let lower = quantity::execute_model(&order, &book, &u, &cfg, 3, None, 6).unwrap();
        assert!(lower.unseen_remainder && lower.qty == Decimal::ONE);
        assert!(quantity::prepare_model(
            edge,
            Decimal::from(100),
            &book,
            &u,
            &cfg,
            3,
            cfg.slippage_bps,
            4
        )
        .is_err());
        order.limit = if buy {
            Decimal::from(10)
        } else {
            dec("9.99").unwrap()
        };
        assert_eq!(
            quantity::execute_model(&order, &book, &u, &cfg, 3, None, 4)
                .unwrap()
                .qty,
            Decimal::ONE
        );
        order.limit = if buy {
            dec("9.99").unwrap()
        } else {
            Decimal::from(10)
        };
        assert_eq!(
            quantity::execute_model(&order, &book, &u, &cfg, 3, None, 4)
                .unwrap()
                .qty,
            Decimal::ZERO
        );
        assert!(quantity::execute_model(&order, &book, &u, &cfg, 1_000_000_004, None, 4).is_err());
        book.invalidate("disconnect");
        assert!(book.execution_side(buy, 4, &cfg, None, 4).is_err());
    }
}

#[test]
fn v4_shadow_removal_and_replenishment_require_evidence() {
    let cfg = config();
    let u = universe(&cfg);
    for buy in [true, false] {
        let edge = bellman_arb::market::Edge { market: 0, buy };
        let original = book::parse(&bbo(0, "9.99", "10", "10", "10", 1), &u, 1, 1)
            .unwrap()
            .unwrap();
        let level = original.observation.levels[usize::from(buy)][0].clone();
        let mut shadow = Shadow::default();
        shadow.update_model(&original, Some(5), 4);
        shadow.consume(edge, level.px, Decimal::from(7));
        shadow.update_model(&original, Some(5), 4);
        assert_eq!(shadow.available(edge, &level), Decimal::from(3));
        let better = if buy {
            bbo(0, "9.98", "10", "9.99", "10", 2)
        } else {
            bbo(0, "10", "10", "10.01", "10", 2)
        };
        shadow.update_model(
            &book::parse(&better, &u, 2, 2).unwrap().unwrap(),
            Some(5),
            4,
        );
        shadow.update_model(&original, Some(5), 4);
        assert_eq!(shadow.available(edge, &level), Decimal::from(3));
        let worse = if buy {
            bbo(0, "9.99", "10", "10.01", "10", 3)
        } else {
            bbo(0, "9.98", "10", "10", "10", 3)
        };
        shadow.update_model(&book::parse(&worse, &u, 3, 3).unwrap().unwrap(), Some(5), 4);
        assert_eq!(shadow.available(edge, &level), Decimal::ZERO);
        shadow.update_model(&original, Some(5), 4);
        assert_eq!(shadow.available(edge, &level), Decimal::from(10));
    }
}

#[test]
fn v4_observed_zero_fill_waits_for_confirmation_and_excludes_later_quotes() {
    let mut e = ready();
    e.model_version = 4;
    let order = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .clone();
    step(
        &mut e,
        order.arrival_ns - 1,
        InputKind::Frame {
            text: bbo(0, "10", "1000", "10.1", "1000", 2),
        },
    );
    assert!(
        !e.accounts[0]
            .attempt
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .arrived
    );
    let events = step(
        &mut e,
        order.arrival_ns + 1,
        InputKind::Frame {
            text: raw(0, "9.99", "10", "1000", 3),
        },
    );
    assert!(events
        .iter()
        .any(|v| v["type"] == "arrived" && v["data"]["fill"]["qty"] == "0"));
    assert_eq!(e.accounts[0].balances[&0], Decimal::from(9900));
    assert!(e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .holdings
        .contains_key(&0));
    e.config.min_profit_bps = Decimal::from(10000);
    step(&mut e, order.confirmation_ns, InputKind::Clock);
    assert!(e.accounts[0].attempt.is_none() && e.accounts[0].paused.is_none());
    assert_eq!(e.accounts[0].balances[&0], Decimal::from(10000));
    assert_eq!(e.accounts[0].unobservable, 0);
}

#[test]
fn production_fee_dust_continues_without_restoring_cash() {
    let cfg = Config {
        dust_limit_usdc: Decimal::from(10),
        latency_ms: vec![250],
        amounts_usdc: vec![Decimal::from(100)],
        ..Config::default()
    };
    let mut e = Engine::new(cfg.clone(), universe(&cfg), None).unwrap();
    step(&mut e, 0, InputKind::Open);
    for (m, b, a) in [(0, "9.99", "10"), (1, "2.2", "2.201"), (2, "5", "5.001")] {
        step(
            &mut e,
            m as u64 + 1,
            InputKind::Frame {
                text: raw(m, b, a, "1000", 1),
            },
        );
    }
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .clone();
    step(
        &mut e,
        p.arrival_ns - 1,
        InputKind::Frame {
            text: raw(0, "9.99", "10", "2", 2),
        },
    );
    for ms in [250, 500, 750] {
        step(&mut e, p.submitted_ns + ms * 1_000_000, InputKind::Clock);
    }
    for (m, b, a) in [(0, "9.99", "10"), (1, "2.2", "2.201"), (2, "5", "5.001")] {
        step(
            &mut e,
            800_000_000 + m as u64,
            InputKind::Frame {
                text: raw(m, b, a, "1000", 3),
            },
        );
    }
    // Isolate this unwind from a new eligibility episode after depth replenishes.
    e.config.min_profit_bps = Decimal::from(10000);
    step(&mut e, p.submitted_ns + 1_000_000_000, InputKind::Clock);
    let a = &e.accounts[0];
    assert!(a.paused.is_none() && a.entry_guard.is_none());
    assert_eq!(a.failed, 1);
    assert_eq!(quantity::amount(&a.balances, 1), dec("0.0006").unwrap());
    assert_eq!(a.balances[&0], dec("9999.94604798").unwrap());
    assert_eq!(a.realized_usdc, a.balances[&0] - Decimal::from(10000));
    let before = a.balances.clone();
    e.config.dust_limit_usdc = dec("0.001").unwrap();
    step(&mut e, 1_010_000_000, InputKind::Clock);
    assert_eq!(
        e.accounts[0].entry_guard.as_deref(),
        Some("dust_limit_exceeded")
    );
    assert_eq!(e.accounts[0].balances, before);
}

#[test]
fn marked_inventory_is_not_cash_and_unknown_exposure_never_resumes() {
    let mut cfg = Config::default();
    cfg.dust_limit_usdc = Decimal::from(10);
    let mut u = universe(&cfg);
    u.tokens.get_mut(&1).unwrap().sz_decimals = 5;
    let mut books = vec![Book::default(); 3];
    for (m, b, a) in [
        (0, "84999", "85000"),
        (1, "85340", "85341"),
        (2, "1", "1.0001"),
    ] {
        books[m].apply(
            &book::parse(&raw(m, b, a, "1000000", 1), &u, 1, 1)
                .unwrap()
                .unwrap(),
        );
    }
    let route = u
        .routes(&cfg)
        .unwrap()
        .into_iter()
        .find(|r| r.funded_edges(&u).unwrap()[0].market == 0)
        .unwrap();
    let est = quantity::estimate(&route, Decimal::from(25), &books, &u, &cfg, 1).unwrap();
    let mark = quantity::mark_inventory(&est.residual, &books, &u, &cfg, 1);
    assert!(est.bps < Decimal::ZERO);
    assert!(est.profit + mark.indicative_usdc.unwrap() > Decimal::ZERO);
    books[1].invalidate("quiet cross");
    // Sub-lot size proves a sell impossible even without that cross's quote.
    assert!(quantity::mark_inventory(&est.residual, &books, &u, &cfg, 1).all_dust);
    let mut a = bellman_arb::paper::Account::new(250, &cfg, 0);
    a.balances.extend(est.residual);
    a.paused = Some("unresolved: missing fill".into());
    let balances = a.balances.clone();
    let mut events = vec![];
    a.check_dust(&books, &u, &cfg, 1, true, &mut events);
    assert!(a.paused.is_some());
    assert_eq!(a.balances, balances);
    assert_eq!(events.last().unwrap()["accepted"], Value::Null);
    assert_eq!(events.last().unwrap()["data"]["accepted"], false);
    books[0].invalidate("gap");
    assert!(quantity::mark_inventory(&a.balances, &books, &u, &cfg, 2)
        .indicative_usdc
        .is_none());
}

#[test]
fn metadata_remap_preserves_pending_orders_and_depletion() {
    let mut e = ready();
    let arrival = e.deadline().unwrap();
    step(&mut e, arrival, InputKind::Clock);
    let old = e.universe.clone();
    let mut new = old.clone();
    new.markets.reverse();
    let mut account = e.accounts[0].clone();
    let before = account.clone();
    account.remap(&old, &new).unwrap();
    let p = account.attempt.as_ref().unwrap().pending.as_ref().unwrap();
    assert_eq!(new.markets[p.order.edge.market].index, 1);
    assert_eq!(account.balances, before.balances);
    assert_eq!(
        account.attempt.as_ref().unwrap().holdings,
        before.attempt.as_ref().unwrap().holdings
    );
    let level = &e.books[0].depth.as_ref().unwrap().levels[1][0];
    assert_eq!(
        account.shadow.available(p.order.edge, level),
        before.shadow.available(
            before
                .attempt
                .as_ref()
                .unwrap()
                .pending
                .as_ref()
                .unwrap()
                .order
                .edge,
            level
        )
    );
    // Delisting: an attempt touching a vanished or re-scaled token ends, its holdings
    // rejoin the balances, and nothing pauses.
    let mut missing = new.clone();
    missing.tokens.remove(&1);
    let mut changed = new;
    changed.tokens.get_mut(&1).unwrap().sz_decimals = 4;
    let reserved = before.attempt.as_ref().unwrap().holdings[&0];
    for broken in [missing, changed] {
        let mut a = e.accounts[0].clone();
        a.remap(&old, &broken).unwrap();
        assert!(a.attempt.is_none() && a.paused.is_none());
        assert_eq!(a.balances[&0], before.balances[&0] + reserved);
    }
    let empty = bellman_arb::paper::Account::new(250, &e.config, old.usdc);
    let mut fewer = old.clone();
    fewer.markets.pop();
    fewer.tokens.remove(&2);
    assert!(empty.clone().remap(&old, &fewer).is_ok());
    let mut legacy_unknown = empty;
    legacy_unknown.unobservable = 1;
    legacy_unknown.remap(&old, &old).unwrap();
    assert!(legacy_unknown
        .paused
        .as_ref()
        .unwrap()
        .starts_with("unresolved"));
    assert_eq!(legacy_unknown.balances[&0], Decimal::from(10000));
}

fn recorded_v3() -> (std::path::PathBuf, std::path::PathBuf, Engine) {
    recorded_v3_rotating(Config::default().rotate_bytes)
}
fn recorded_v3_rotating(rotate_bytes: u64) -> (std::path::PathBuf, std::path::PathBuf, Engine) {
    let cfg = Config {
        taker_fee_bps: Decimal::from(7),
        dust_limit_usdc: Decimal::from(10),
        rotate_bytes,
        ..config()
    };
    let mut kinds = vec![(0, InputKind::Open)];
    for (m, b, a) in [(0, "9.99", "10"), (1, "2", "2.01"), (2, "5", "5.001")] {
        kinds.push((
            m as u64 + 1,
            InputKind::Frame {
                text: raw(m, b, a, "1000", 1),
            },
        ));
    }
    kinds.push((2_000_000_000, InputKind::Stop { reason: "test complete".into() }));
    record_run(cfg, 3, kinds)
}

fn record_run(
    cfg: Config,
    format: u32,
    kinds: impl IntoIterator<Item = (u64, InputKind)>,
) -> (std::path::PathBuf, std::path::PathBuf, Engine) {
    let u = universe(&cfg);
    let root =
        std::env::temp_dir().join(format!("bellman-run-{}", bellman_arb::hyperliquid::utc_ns()));
    let journal = Journal::open(
        &root,
        Manifest {
            format,
            observer_only: false,
            run_id: "run-1".into(),
            created_utc_ns: 0,
            config: cfg.clone(),
            universe: u.clone(),
            initial_accounts: None,
            source_version: "test".into(),
            cpu_quota: "test".into(),
            raw_metadata: None,
            paper_epoch: None,
            predecessor_run_id: None,
        },
    )
    .unwrap();
    let dir = journal.dir.clone();
    let mut e = Engine::new(cfg, u, None).unwrap();
    e.model_version = journal::model_of(format);
    for (now, kind) in kinds {
        let generation = e.generation + u64::from(matches!(kind, InputKind::Open));
        let x = Input { generation, ..input(&e, now, kind) };
        let mut events = e.step(&x).unwrap();
        e.complete_step(&x, now, &mut events).unwrap();
        if matches!(x.event, InputKind::Frame { .. }) {
            e.stats.receipt_to_decision.record(0);
            e.stats.processing.record(0);
        }
        if matches!(x.event, InputKind::Stop { .. }) {
            events.push(bellman_arb::journal::checkpoint("run-1", &e));
        }
        journal
            .record(Record {
                input: x,
                completed_ns: now,
                events,
            })
            .unwrap();
    }
    let mut report = e.report();
    report["recording_complete"] = true.into();
    report["recovery"] = bellman_arb::journal::checkpoint("run-1", &e);
    journal.finish(report).unwrap();
    (root, dir, e)
}

#[test]
fn malformed_frame_survives_recording_reconnect_and_verified_replay() {
    use std::io::BufRead;
    let cfg = Config {
        local_timing: Some(bellman_arb::config::LocalTiming::measured(100)),
        ..config()
    };
    let incomplete = r#"{"_hub_ref":"#;
    let (root, dir, recorded) = record_run(cfg, 10, [
        (0, InputKind::Open),
        (1, InputKind::Frame { text: incomplete.into() }),
        (2, InputKind::Close { reason: "invalid frame".into() }),
        (3, InputKind::Open),
        (4, InputKind::Frame { text: raw(0, "9.99", "10", "1000", 1) }),
        (5, InputKind::Stop { reason: "test complete".into() }),
    ]);
    let mut lines = journal::open_segment(&dir.join("events-00000.jsonl")).unwrap().lines();
    let invalid: Record = serde_json::from_str(&lines.nth(1).unwrap().unwrap()).unwrap();
    assert!(matches!(&invalid.input.event, InputKind::Frame { text } if text == incomplete));
    assert!(invalid.events.iter().any(|v| v["type"] == "invalid_frame"));
    let replay = journal::replay(&dir, None, true).unwrap();
    assert_eq!(replay.stats.invalid, 1);
    assert_eq!(replay.stats.reconnects, 2);
    assert_eq!(replay.stats.accepted_books, 1);
    assert_eq!(replay.report(), recorded.report());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn v4_epochs_preserve_predecessor_and_never_repeat_funding() {
    let (root, prior, baseline) = recorded_v3();
    let original = std::fs::read(prior.join("final.json")).unwrap();
    let selection = bellman_arb::journal::paper_epoch(&root, Some(&prior), Some("epoch4")).unwrap();
    assert_eq!(
        selection,
        (Some("epoch4".into()), Some("run-1".into()), true)
    );
    let mut previous = prior.clone();
    for id in ["epoch4", "epoch5"] {
        let mut e = Engine::new(baseline.config.clone(), baseline.universe.clone(), None).unwrap();
        e.model_version = 4;
        e.paper_epoch = Some(id.into());
        e.predecessor_run_id = Some(previous.file_name().unwrap().to_str().unwrap().into());
        // A restored account below initial funding must stay below initial funding.
        e.accounts[0].balances.insert(0, Decimal::from(9500));
        let run_id = format!("run-{id}");
        let j = Journal::open(
            &root,
            Manifest {
                format: 4,
                observer_only: false,
                run_id: run_id.clone(),
                created_utc_ns: 0,
                config: e.config.clone(),
                universe: e.universe.clone(),
                initial_accounts: Some(e.accounts.clone()),
                source_version: "test".into(),
                cpu_quota: "test".into(),
                raw_metadata: None,
                paper_epoch: e.paper_epoch.clone(),
                predecessor_run_id: e.predecessor_run_id.clone(),
            },
        )
        .unwrap();
        let dir = j.dir.clone();
        let x = input(
            &e,
            1,
            InputKind::Stop {
                reason: "test".into(),
            },
        );
        let mut events = e.step(&x).unwrap();
        e.complete_step(&x, 1, &mut events).unwrap();
        events.push(bellman_arb::journal::checkpoint(&run_id, &e));
        j.record(Record {
            input: x,
            completed_ns: 1,
            events,
        })
        .unwrap();
        let mut report = e.report();
        report["recording_complete"] = true.into();
        report["recovery"] = bellman_arb::journal::checkpoint(&run_id, &e);
        j.finish(report).unwrap();
        assert_eq!(
            bellman_arb::journal::replay(&dir, None, true)
                .unwrap()
                .report(),
            e.report()
        );
        assert_eq!(
            bellman_arb::journal::recover(&dir).unwrap().1[0].balances[&0],
            Decimal::from(9500)
        );
        assert!(
            !bellman_arb::journal::paper_epoch(&root, Some(&dir), Some(id))
                .unwrap()
                .2
        );
        assert_eq!(std::fs::read(prior.join("final.json")).unwrap(), original);
        let options = ReplayOptions { verify: true, execution_model: Some(4), ..Default::default() };
        assert!(journal::replay_with_options(&dir, options).is_err());
        previous = dir;
    }
    assert!(bellman_arb::journal::paper_epoch(&root, Some(&previous), Some("epoch4")).is_err());
    assert_eq!(
        bellman_arb::journal::paper_epoch(&root, Some(&previous), None)
            .unwrap()
            .0
            .as_deref(),
        Some("epoch5")
    );
    let final_path = previous.join("final.json");
    let mut damaged: Value = serde_json::from_slice(&std::fs::read(&final_path).unwrap()).unwrap();
    damaged["accounts"][0]["balances"]["0"] = "10000".into();
    std::fs::write(final_path, serde_json::to_vec(&damaged).unwrap()).unwrap();
    assert!(bellman_arb::journal::paper_epoch(&root, Some(&previous), Some("epoch6")).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn clean_checkpoint_and_forced_negative_replay_use_real_accounting() {
    let (root, dir, e) = recorded_v3();
    let replay = bellman_arb::journal::replay(&dir, None, true).unwrap();
    assert_eq!(e.report(), replay.report());
    let (_, restored) = bellman_arb::journal::recover(&dir).unwrap();
    assert_eq!(
        serde_json::to_value(restored).unwrap(),
        serde_json::to_value(&e.accounts).unwrap()
    );
    let force = bellman_arb::engine::Diagnostic {
        route: "1B>2S>3S".into(),
        amount: Decimal::from(100),
        after_ns: 0,
    };
    let options = ReplayOptions { diagnostic: Some(force.clone()), ..Default::default() };
    let diagnostic = journal::replay_with_options(&dir, options).unwrap();
    assert_eq!(diagnostic.accounts[0].completed, 1);
    assert!(diagnostic.accounts[0].realized_usdc < Decimal::ZERO);
    assert_eq!(diagnostic.accounts[0].tried.len(), 1);
    assert_eq!(diagnostic.report()["execution_performance_included"], false);
    assert!(diagnostic
        .diagnostic_journal
        .iter()
        .any(|v| v["type"] == "confirmed"));
    let options = ReplayOptions { verify: true, diagnostic: Some(force), ..Default::default() };
    assert!(journal::replay_with_options(&dir, options).is_err());
    let path = dir.join("final.json");
    let mut corrupt: Value = serde_json::from_reader(std::fs::File::open(&path).unwrap()).unwrap();
    corrupt["accounts"][0]["balances"]["0"] = "999999".into();
    bellman_arb::journal::write_json(&path, &corrupt).unwrap();
    assert!(bellman_arb::journal::recover(&dir).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn unclean_stop_recovers_from_minute_summary_without_replay() {
    let (root, dir, e) = recorded_v3();
    std::fs::remove_file(dir.join("final.json")).unwrap();
    bellman_arb::journal::write_json(&dir.join("status.json"), &e.report()).unwrap();
    // A journal that cannot be replayed (e.g. archive frames lost) must not block recovery.
    std::fs::write(dir.join("events-00000.jsonl"), "{\"unreplayable\"\n").unwrap();
    let (_, restored) = bellman_arb::journal::recover(&dir).unwrap();
    assert_eq!(
        serde_json::to_value(restored).unwrap(),
        serde_json::to_value(&e.accounts).unwrap()
    );
    // Without a summary, the replay fallback still refuses the corrupt journal.
    std::fs::remove_file(dir.join("status.json")).unwrap();
    assert!(bellman_arb::journal::recover(&dir).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn closed_segments_are_compressed_and_replay_identically() {
    use std::io::Read;
    let segments = |dir: &std::path::Path| {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("events-"))
            .collect();
        v.sort();
        v
    };
    let expected = [
        "events-00000.jsonl.zst",
        "events-00001.jsonl.zst",
        "events-00002.jsonl.zst",
        "events-00003.jsonl.zst",
        "events-00004.jsonl", // the newest segment stays plain
    ];
    let (root, dir, e) = recorded_v3_rotating(1); // every record closes the previous segment
    assert_eq!(segments(&dir), expected);
    assert_eq!(e.report(), bellman_arb::journal::replay(&dir, None, true).unwrap().report());
    let (_, restored) = bellman_arb::journal::recover(&dir).unwrap();
    assert_eq!(
        serde_json::to_value(restored).unwrap(),
        serde_json::to_value(&e.accounts).unwrap()
    );
    // A crash between rename and delete leaves both copies: the plain original is read,
    // and `compact` finishes the job.
    let mut text = String::new();
    bellman_arb::journal::open_segment(&dir.join("events-00001.jsonl.zst"))
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    std::fs::write(dir.join("events-00001.jsonl"), &text).unwrap();
    assert_eq!(bellman_arb::journal::event_files(&dir).unwrap()[1], dir.join("events-00001.jsonl"));
    assert_eq!(e.report(), bellman_arb::journal::replay(&dir, None, true).unwrap().report());
    bellman_arb::journal::compact(&root).unwrap();
    assert_eq!(segments(&dir), expected);
    assert_eq!(e.report(), bellman_arb::journal::replay(&dir, None, true).unwrap().report());
    std::fs::remove_file(dir.join("events-00002.jsonl.zst")).unwrap();
    assert!(bellman_arb::journal::event_files(&dir).is_err(), "a gap must still be refused");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn v3_clean_report_requires_durable_terminal_checkpoint() {
    let cfg = config();
    let root = std::env::temp_dir().join(format!(
        "bellman-no-stop-{}",
        bellman_arb::hyperliquid::utc_ns()
    ));
    let u = universe(&cfg);
    let e = Engine::new(cfg.clone(), u.clone(), None).unwrap();
    let j = Journal::open(
        &root,
        Manifest {
            format: 3,
            observer_only: false,
            run_id: "run-1".into(),
            created_utc_ns: 0,
            config: cfg,
            universe: u,
            initial_accounts: None,
            source_version: "test".into(),
            cpu_quota: "test".into(),
            raw_metadata: None,
            paper_epoch: None,
            predecessor_run_id: None,
        },
    )
    .unwrap();
    let dir = j.dir.clone();
    let mut report = e.report();
    report["recording_complete"] = true.into();
    report["recovery"] = bellman_arb::journal::checkpoint("run-1", &e);
    assert!(j.finish(report).is_err());
    assert!(!dir.join("final.json").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn terminal_checkpoint_retains_reservation_and_refuses_reconciliation() {
    let original = ready();
    let mut cfg = original.config.clone();
    cfg.dust_limit_usdc = Decimal::from(10);
    let mut e = Engine::new(
        cfg.clone(),
        original.universe.clone(),
        Some(original.accounts.clone()),
    )
    .unwrap();
    let root = std::env::temp_dir().join(format!(
        "bellman-pending-checkpoint-{}",
        bellman_arb::hyperliquid::utc_ns()
    ));
    let j = Journal::open(
        &root,
        Manifest {
            format: 3,
            observer_only: false,
            run_id: "run-1".into(),
            created_utc_ns: 0,
            config: cfg,
            universe: e.universe.clone(),
            initial_accounts: Some(e.accounts.clone()),
            source_version: "test".into(),
            cpu_quota: "test".into(),
            raw_metadata: None,
            paper_epoch: None,
            predecessor_run_id: None,
        },
    )
    .unwrap();
    let dir = j.dir.clone();
    let x = input(
        &e,
        10,
        InputKind::Stop {
            reason: "operator stop".into(),
        },
    );
    let mut events = e.step(&x).unwrap();
    e.complete_step(&x, 10, &mut events).unwrap();
    events.push(bellman_arb::journal::checkpoint("run-1", &e));
    j.record(Record {
        input: x,
        completed_ns: 10,
        events,
    })
    .unwrap();
    let mut report = e.report();
    report["recording_complete"] = true.into();
    report["recovery"] = bellman_arb::journal::checkpoint("run-1", &e);
    j.finish(report).unwrap();
    let (_, accounts) = bellman_arb::journal::recover(&dir).unwrap();
    assert_eq!(
        serde_json::to_value(&accounts).unwrap(),
        serde_json::to_value(&e.accounts).unwrap()
    );
    assert_eq!(accounts[0].balances[&0], Decimal::from(9900));
    assert!(accounts[0].attempt.is_some());
    bellman_arb::journal::replay(&dir, None, true).unwrap();
    let events = step(&mut e, 11, InputKind::ReconcileDust { latency_ms: 250 });
    assert!(events
        .iter()
        .any(|v| v["type"] == "dust_reconciliation" && v["data"]["accepted"] == false));
    assert!(e.accounts[0].paused.is_some());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn depth_coverage_expires_independently_and_empty_route_reactivates() {
    let mut e = ready();
    e.config.depth_age_ms = 100;
    step(
        &mut e,
        4,
        InputKind::Frame {
            text: raw(0, "9.99", "10", "1000", 2),
        },
    );
    step(&mut e, 101_000_000, InputKind::Clock);
    assert_eq!(e.report()["coverage"]["executable_depth_routes"], 0);
    assert_eq!(e.report()["coverage"]["fresh_price_routes"], 2);
    let before = e.report()["coverage"]["depth_route_ns"].as_u64().unwrap();
    step(&mut e, 110_000_000, InputKind::Clock);
    assert_eq!(
        e.report()["coverage"]["depth_route_ns"].as_u64().unwrap(),
        before
    );
    step(
        &mut e,
        120_000_000,
        InputKind::Frame {
            text: json!({"channel":"l2Book","data":{"coin":"@1","time":2,"levels":[[],[]]}})
                .to_string(),
        },
    );
    assert!(e.report()["coverage"]["dormant_routes"].as_u64().unwrap() > 0);
    for m in 0..3 {
        step(
            &mut e,
            130_000_000 + m as u64,
            InputKind::Frame {
                text: raw(m, "1", "1.01", "1000", 3),
            },
        );
    }
    assert_eq!(e.report()["coverage"]["dormant_routes"], 0);
    assert_eq!(e.report()["coverage"]["executable_depth_routes"], 2);
}

#[tokio::test]
async fn quiet_feed_order_deadline_uses_one_shot_timer() {
    let clock = bellman_arb::hyperliquid::Clock::new();
    let mut e = ready();
    let due = e.deadline().unwrap();
    tokio::time::sleep_until(clock.deadline(due)).await;
    let now = clock.ns();
    assert!(now >= due);
    let events = step(&mut e, now, InputKind::Clock);
    assert!(events
        .iter()
        .any(|v| v["type"] == "arrived" && v["scheduled_ns"] == due));
    assert!(
        e.accounts[0]
            .attempt
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .arrived
    );
    println!("ONE_SHOT_TIMER dispatch_lag_ns={}", now - due);
}
fn universe(cfg: &Config) -> Universe {
    Universe::parse(&json!({"tokens":[
    {"index":0,"name":"USDC","tokenId":"usd","szDecimals":8,"weiDecimals":8},
    {"index":1,"name":"A","tokenId":"a","szDecimals":3,"weiDecimals":8},
    {"index":2,"name":"B","tokenId":"b","szDecimals":3,"weiDecimals":8}],
    "universe":[{"index":1,"name":"@1","tokens":[1,0]},{"index":2,"name":"@2","tokens":[1,2]},{"index":3,"name":"@3","tokens":[2,0]}]}),cfg).unwrap()
}
fn raw(m: usize, bid: &str, ask: &str, size: &str, time: u64) -> String {
    json!({"channel":"l2Book","data":{"coin":format!("@{}",m+1),"time":time,"levels":[[{"px":bid,"sz":size}],[{"px":ask,"sz":size}]]}}).to_string()
}
fn input(e: &Engine, now: u64, kind: InputKind) -> Input {
    Input {
        sequence: e.last_sequence + 1,
        generation: 1,
        receipt_ns: now,
        receipt_utc_ns: now + 1_000_000_000,
        process_ns: now,
        hot_started_ns: 0,
        hot_done_ns: 0,
        event: kind,
    }
}
fn step(e: &mut Engine, now: u64, kind: InputKind) -> Vec<Value> {
    e.step(&input(e, now, kind)).unwrap()
}
fn ready() -> Engine {
    let cfg = config();
    let mut e = Engine::new(cfg.clone(), universe(&cfg), None).unwrap();
    step(&mut e, 0, InputKind::Open);
    for (m, b, a) in [(0, "9.99", "10"), (1, "2.02", "2.021"), (2, "5", "5.001")] {
        step(
            &mut e,
            m as u64 + 1,
            InputKind::Frame {
                text: raw(m, b, a, "1000", 1),
            },
        );
    }
    e
}

#[test]
fn saved_metadata_identity_and_complete_cycles() {
    let raw: Value = serde_json::from_str(
        include_str!("../review/hyperliquid_spot_snapshot.json").trim_start_matches('\u{feff}'),
    )
    .unwrap();
    let cfg = Config::default();
    let u = Universe::parse(&raw, &cfg).unwrap();
    let routes = u.routes(&cfg).unwrap();
    assert_eq!(u.markets.len(), 330);
    assert_eq!(raw[1].as_array().unwrap().len(), 885);
    assert_eq!(routes.len(), 210);
    let mut count = BTreeMap::new();
    for r in &routes {
        *count.entry(r.edges.len()).or_insert(0) += 1;
        for i in 0..r.edges.len() {
            assert_eq!(r.edges[i].to(&u), r.edges[(i + 1) % r.edges.len()].from(&u));
        }
    }
    assert_eq!(count, BTreeMap::from([(3, 28), (4, 90), (5, 44), (6, 48)]));
    assert_eq!(
        Engine::new(cfg, u, None).unwrap().selected_coins().len(),
        29
    );
}
#[test]
fn duplicate_display_names_do_not_merge_assets() {
    let cfg = config();
    let mut u = universe(&cfg);
    u.tokens.get_mut(&2).unwrap().name = "A".into();
    assert_eq!(u.routes(&cfg).unwrap().len(), 2);
}
#[test]
fn all_210_route_identities_remain_observable() {
    let cfg = Config::default();
    let raw: Value =
        serde_json::from_str(include_str!("../review/hyperliquid_spot_snapshot.json")).unwrap();
    let u = Universe::parse(&raw, &cfg).unwrap();
    let mut e = Engine::new(cfg, u, None).unwrap();
    step(&mut e, 0, InputKind::Open);
    for (i, coin) in e.selected_coins().iter().enumerate() {
        let text = json!({"channel":"l2Book","data":{"coin":coin,"time":1,"levels":[[{"px":"1","sz":"100000"}],[{"px":"1","sz":"100000"}]]}}).to_string();
        step(&mut e, i as u64 + 1, InputKind::Frame { text });
    }
    assert_eq!(e.states.iter().filter(|s| s.net_bps.is_some()).count(), 210);
    assert_eq!(
        e.routes
            .iter()
            .map(|r| &r.id)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        210
    );
    assert!(e.states.iter().all(|s| s.net_bps.unwrap() < 0.0));
}
#[test]
fn bad_metadata_reference_is_rejected() {
    let cfg = config();
    let mut v = serde_json::to_value(universe(&cfg)).unwrap();
    v["tokens"] = json!([]);
    assert!(Universe::parse(&v, &cfg).is_err());
}
#[test]
fn fractional_fee_and_threshold_are_unrounded() {
    let cfg = config();
    let u = universe(&cfg);
    let mut e = Engine::new(cfg, u, None).unwrap();
    step(&mut e, 0, InputKind::Open);
    for (m, b, a) in [(0, "1", "1"), (1, "1", "1"), (2, "1.00046", "1.00046")] {
        step(
            &mut e,
            m as u64 + 1,
            InputKind::Frame {
                text: raw(m, b, a, "100000", 1),
            },
        );
    }
    assert!(e
        .states
        .iter()
        .any(|s| s.net_bps.is_some_and(|b| b > 4.5 && b < 5.0)));
    assert!(e.accounts[0].attempt.is_none());
}
#[test]
fn latency_arrival_confirmation_and_conservation() {
    let mut e = ready();
    let start = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .submitted_ns;
    step(&mut e, start + 249_000_000, InputKind::Clock);
    assert!(
        !e.accounts[0]
            .attempt
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .arrived
    );
    step(&mut e, start + 250_000_000, InputKind::Clock);
    let a = e.accounts[0].attempt.as_ref().unwrap();
    assert!(a.pending.as_ref().unwrap().arrived);
    assert_eq!(quantity::amount(&a.holdings, 1), Decimal::ZERO);
    step(&mut e, start + 499_000_000, InputKind::Clock);
    assert_eq!(e.accounts[0].attempt.as_ref().unwrap().next, 0);
    step(&mut e, start + 500_000_000, InputKind::Clock);
    let a = e.accounts[0].attempt.as_ref().unwrap();
    assert_eq!(a.next, 1);
    assert_eq!(
        a.pending.as_ref().unwrap().submitted_ns,
        start + 500_000_000
    );
    assert_eq!(quantity::amount(&a.holdings, 1), Decimal::from(10));
    for ms in [750, 1000, 1250, 1500] {
        step(&mut e, start + ms * 1_000_000, InputKind::Clock);
    }
    assert!(e.accounts[0].attempt.is_none());
    assert_eq!(e.accounts[0].completed, 1);
    assert_eq!(e.accounts[0].balances[&0], Decimal::from(10001));
    step(&mut e, start + 1_600_000_000, InputKind::Clock);
    assert!(
        e.accounts[0].attempt.is_none(),
        "same eligibility episode must not reenter"
    );
}
#[test]
fn future_quote_cannot_rewrite_arrival() {
    let mut e = ready();
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .clone();
    step(
        &mut e,
        p.arrival_ns + 1,
        InputKind::Frame {
            text: raw(0, "19", "20", "1000", 2),
        },
    );
    let f = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .fill
        .as_ref()
        .unwrap();
    assert_eq!(f.qty, Decimal::from(10));
    assert_eq!(f.spent, Decimal::from(100));
}
#[test]
fn partial_fill_is_unwound_not_magically_restored() {
    let mut e = ready();
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .clone();
    step(
        &mut e,
        p.arrival_ns - 1,
        InputKind::Frame {
            text: raw(0, "9.99", "10", "2", 2),
        },
    );
    step(&mut e, p.arrival_ns, InputKind::Clock);
    assert_eq!(
        e.accounts[0]
            .attempt
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .fill
            .as_ref()
            .unwrap()
            .qty,
        Decimal::from(2)
    );
    for ns in [
        p.confirmation_ns,
        p.confirmation_ns + 250_000_000,
        p.confirmation_ns + 500_000_000,
    ] {
        step(&mut e, ns, InputKind::Clock);
    }
    assert!(e.accounts[0].attempt.is_none());
    assert_eq!(e.accounts[0].failed, 1);
    assert_eq!(e.accounts[0].balances[&0], dec("9999.98").unwrap());
}
#[test]
fn unavailable_arrival_is_censored() {
    let mut e = ready();
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .clone();
    step(
        &mut e,
        p.arrival_ns - 1,
        InputKind::Close {
            reason: "test disconnect".into(),
        },
    );
    step(&mut e, p.confirmation_ns, InputKind::Clock);
    assert_eq!(e.accounts[0].unobservable, 1);
    assert_eq!(e.accounts[0].realized_usdc, Decimal::ZERO);
    assert_eq!(e.accounts[0].balances[&0], Decimal::from(9900));
    assert!(e.accounts[0].attempt.is_some());
    assert!(e.accounts[0]
        .paused
        .as_ref()
        .unwrap()
        .starts_with("unresolved"));
}
#[test]
fn unchanged_snapshot_does_not_refill_shadow() {
    let cfg = config();
    let u = universe(&cfg);
    let up = book::parse(&raw(0, "9.99", "10", "20", 1), &u, 1, 1)
        .unwrap()
        .unwrap();
    let mut shadow = Shadow::default();
    shadow.update(&up);
    let mut b = Book::default();
    b.apply(&up);
    let edge = bellman_arb::market::Edge {
        market: 0,
        buy: true,
    };
    let o = quantity::prepare(edge, Decimal::from(100), &b, &u, &cfg, 1, Decimal::ZERO).unwrap();
    quantity::execute(&o, &b, &u, &cfg, 1, Some(&mut shadow)).unwrap();
    shadow.update(&up);
    assert_eq!(
        shadow.available(edge, &up.observation.levels[1][0]),
        Decimal::from(10)
    );
    let newer = book::parse(&raw(0, "9.99", "10", "25", 2), &u, 2, 2)
        .unwrap()
        .unwrap();
    shadow.update(&newer);
    assert_eq!(
        shadow.available(edge, &newer.observation.levels[1][0]),
        Decimal::from(15)
    );
}
#[test]
fn empty_book_is_known_zero_fill_and_reappearance_replenishes() {
    let mut e = ready();
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .clone();
    let text =
        json!({"channel":"l2Book","data":{"coin":"@1","time":2,"levels":[[],[]]}}).to_string();
    let ev = step(&mut e, p.arrival_ns - 1, InputKind::Frame { text });
    assert!(ev
        .iter()
        .any(|x| x["type"] == "episode_ended" && x["censored"] == false));
    step(&mut e, p.confirmation_ns, InputKind::Clock);
    assert_eq!(e.accounts[0].unobservable, 0);
    assert_eq!(e.accounts[0].failed, 1);
    assert_eq!(e.accounts[0].balances[&0], Decimal::from(10000));
    let up = book::parse(&raw(0, "9.99", "10", "20", 3), &e.universe, 1, 1)
        .unwrap()
        .unwrap();
    e.accounts[0].shadow.update(&up);
    let edge = bellman_arb::market::Edge {
        market: 0,
        buy: true,
    };
    assert_eq!(
        e.accounts[0]
            .shadow
            .available(edge, &up.observation.levels[1][0]),
        Decimal::from(20)
    );
    let null = book::parse(
        r#"{"channel":"bbo","data":{"coin":"@1","time":4,"bbo":[null,null]}}"#,
        &e.universe,
        2,
        2,
    )
    .unwrap()
    .unwrap();
    e.books[0].apply(&null);
    assert!(e.books[0].known_empty(true, 2, &e.config));
}
#[test]
fn restart_preserves_consumed_shadow_liquidity() {
    let mut e = ready();
    let up = book::parse(&raw(0, "9.99", "10", "20", 2), &e.universe, 1, 1)
        .unwrap()
        .unwrap();
    let edge = bellman_arb::market::Edge {
        market: 0,
        buy: true,
    };
    let a = &mut e.accounts[0];
    a.shadow.update(&up);
    a.shadow.consume(edge, Decimal::from(10), Decimal::from(7));
    a.interrupt("restart");
    let mut saved: bellman_arb::paper::Account =
        serde_json::from_str(&serde_json::to_string(a).unwrap()).unwrap();
    saved.shadow.update(&up);
    assert_eq!(
        saved.shadow.available(edge, &up.observation.levels[1][0]),
        Decimal::from(13)
    );
}
#[test]
fn restart_pointer_survives_a_backward_wall_clock() {
    let root = std::env::temp_dir().join(format!(
        "bellman-clock-{}",
        bellman_arb::hyperliquid::utc_ns()
    ));
    let cfg = config();
    for id in ["run-200", "run-100"] {
        let j = Journal::open(
            &root,
            Manifest {
                format: 2,
                observer_only: false,
                run_id: id.into(),
                created_utc_ns: 0,
                config: cfg.clone(),
                universe: universe(&cfg),
                initial_accounts: None,
                source_version: "test".into(),
                cpu_quota: "test".into(),
                raw_metadata: None,
                paper_epoch: None,
                predecessor_run_id: None,
            },
        )
        .unwrap();
        j.finish(json!({})).unwrap();
    }
    assert_eq!(
        bellman_arb::journal::latest(&root).unwrap().unwrap(),
        root.join("run-100")
    );
    std::fs::remove_file(root.join("run-100/manifest.json")).unwrap();
    assert!(bellman_arb::journal::latest(&root).is_err());
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn decimal_fees_lots_and_minimum_notional() {
    let mut cfg = config();
    cfg.taker_fee_bps = dec("7.125").unwrap();
    let u = universe(&cfg);
    let up = book::parse(&raw(0, "9.99", "10", "1000", 1), &u, 1, 1)
        .unwrap()
        .unwrap();
    let mut b = Book::default();
    b.apply(&up);
    let edge = bellman_arb::market::Edge {
        market: 0,
        buy: true,
    };
    assert!(quantity::prepare(edge, dec("9.99").unwrap(), &b, &u, &cfg, 1, Decimal::ZERO).is_err());
    let o = quantity::prepare(
        edge,
        dec("100.009").unwrap(),
        &b,
        &u,
        &cfg,
        1,
        Decimal::ZERO,
    )
    .unwrap();
    let f = quantity::execute(&o, &b, &u, &cfg, 1, None).unwrap();
    assert_eq!(f.spent, Decimal::from(100));
    assert_eq!(f.qty, Decimal::from(10));
    assert_eq!(f.received + f.fee, f.gross);
    assert_eq!(f.fee, dec("0.007125").unwrap());
}
#[test]
fn bbo_does_not_refresh_stale_depth_or_pongs_refresh_books() {
    let mut cfg = config();
    cfg.depth_age_ms = 1;
    let u = universe(&cfg);
    let mut b = Book::default();
    b.apply(
        &book::parse(&raw(0, "9.99", "10", "1000", 10), &u, 1, 1)
            .unwrap()
            .unwrap(),
    );
    let bbo=json!({"channel":"bbo","data":{"coin":"@1","time":11,"bbo":[{"px":"9.99","sz":"1000"},{"px":"10","sz":"1000"}]}}).to_string();
    b.apply(
        &book::parse(&bbo, &u, 2_000_000, 2_000_000)
            .unwrap()
            .unwrap(),
    );
    assert!(b.top(2_000_000, &cfg).is_some());
    assert!(b.depth(2_000_000, &cfg).is_err());
    assert!(book::parse(r#"{"channel":"pong"}"#, &u, 3, 3)
        .unwrap()
        .is_none());
    assert!(!b.apply(
        &book::parse(&raw(0, "9", "10", "1000", 9), &u, 3_000_000, 3_000_000)
            .unwrap()
            .unwrap()
    ));
}
#[test]
fn invalid_prices_sizes_and_crosses_rejected() {
    let cfg = config();
    let u = universe(&cfg);
    for (b, a, s) in [
        ("NaN", "10", "1"),
        ("11", "10", "1"),
        ("9", "10", "0"),
        ("0", "10", "1"),
    ] {
        assert!(book::parse(&raw(0, b, a, s, 1), &u, 1, 1).is_err());
    }
    assert!(book::parse(
        r#"{"channel":"bbo","data":{"coin":"@1","time":1,"bbo":[null]}}"#,
        &u,
        1,
        1
    )
    .is_err());
    assert!(book::parse(
        r#"{"channel":"subscriptionResponse","data":{"method":"subscribe"}}"#,
        &u,
        1,
        1
    )
    .unwrap()
    .is_none());
}
#[test]
fn no_arbitrage_moving_single_market() {
    let cfg = config();
    let mut u = universe(&cfg);
    u.markets.truncate(1);
    assert!(u.routes(&cfg).unwrap().is_empty());
    for i in 0..100 {
        let p = 10.0 + i as f64;
        let es = [
            (
                bellman_arb::market::Edge {
                    market: 0,
                    buy: false,
                },
                -p.ln(),
            ),
            (
                bellman_arb::market::Edge {
                    market: 0,
                    buy: true,
                },
                (p + 1.0).ln(),
            ),
        ];
        assert!(negative_cycle(&u, &es).unwrap().is_none());
    }
}
#[test]
fn bf_finds_forward_witness() {
    let e = ready();
    let mut weights = Vec::new();
    for m in 0..e.universe.markets.len() {
        for buy in [false, true] {
            let edge = bellman_arb::market::Edge { market: m, buy };
            use rust_decimal::prelude::ToPrimitive;
            let p = e.books[m]
                .price(edge, e.now, &e.config)
                .unwrap()
                .to_f64()
                .unwrap();
            weights.push((edge, if buy { p.ln() } else { -p.ln() }));
        }
    }
    let c = negative_cycle(&e.universe, &weights).unwrap().unwrap();
    for i in 0..c.len() {
        assert_eq!(c[i].to(&e.universe), c[(i + 1) % c.len()].from(&e.universe));
    }
}
#[test]
fn clock_jump_does_not_change_monotonic_latency() {
    let mut e = ready();
    let at = e.now + 10;
    let mut x = input(&e, at, InputKind::Clock);
    x.receipt_utc_ns = 1;
    e.step(&x).unwrap();
    assert_eq!(e.stats.utc_backsteps, 1);
    assert!(
        !e.accounts[0]
            .attempt
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .arrived
    );
}
#[test]
fn restart_keeps_reserved_funds_and_marks_pending_unresolved() {
    let mut e = ready();
    let before = e.accounts[0].balances.clone();
    e.accounts[0].interrupt("gap");
    assert!(e.accounts[0]
        .paused
        .as_ref()
        .unwrap()
        .starts_with("unresolved"));
    assert_eq!(before, e.accounts[0].balances);
    assert!(e.accounts[0].attempt.is_some());
}
#[test]
fn journal_roundtrip_replays_actual_path() {
    let cfg = config();
    let u = universe(&cfg);
    let temp = std::env::temp_dir().join(format!(
        "bellman-test-{}",
        bellman_arb::hyperliquid::utc_ns()
    ));
    let m = Manifest {
        format: 2,
        observer_only: false,
        run_id: "run-1".into(),
        created_utc_ns: 0,
        config: cfg.clone(),
        universe: u.clone(),
        initial_accounts: None,
        source_version: "test".into(),
        cpu_quota: "test".into(),
        raw_metadata: None,
        paper_epoch: None,
        predecessor_run_id: None,
    };
    let j = Journal::open(&temp, m).unwrap();
    let dir = j.dir.clone();
    let mut e = Engine::new(cfg, u, None).unwrap();
    e.model_version = 2;
    let mut kinds = vec![(0, InputKind::Open)];
    for (m, b, a) in [(0, "9.99", "10"), (1, "2.02", "2.021"), (2, "5", "5.001")] {
        kinds.push((
            m as u64 + 1,
            InputKind::Frame {
                text: raw(m, b, a, "1000", 1),
            },
        ));
    }
    kinds.push((1_500_000_003, InputKind::Clock));
    for (now, kind) in kinds {
        let x = input(&e, now, kind);
        let events = e.step(&x).unwrap();
        j.record(Record {
            input: x,
            completed_ns: now,
            events,
        })
        .unwrap();
    }
    j.finish(e.report()).unwrap();
    let replay = bellman_arb::journal::replay(&dir, None, true).unwrap();
    assert_eq!(
        serde_json::to_value(e.accounts).unwrap(),
        serde_json::to_value(replay.accounts).unwrap()
    );
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
fn overlapping_cycles_are_all_evaluated() {
    let cfg = config();
    let mut u = universe(&cfg);
    let mut t = u.tokens[&2].clone();
    t.index = 3;
    t.name = "C".into();
    t.token_id = "c".into();
    u.tokens.insert(3, t);
    let mut m = u.markets[1].clone();
    m.index = 4;
    m.coin = "@4".into();
    m.quote = 3;
    u.markets.push(m);
    let mut m = u.markets[2].clone();
    m.index = 5;
    m.coin = "@5".into();
    m.base = 3;
    u.markets.push(m);
    let mut e = Engine::new(cfg, u, None).unwrap();
    step(&mut e, 0, InputKind::Open);
    for (m, b, a) in [
        (0, "9.99", "10"),
        (1, "2.02", "2.021"),
        (2, "5", "5.001"),
        (3, "2.04", "2.041"),
        (4, "5", "5.001"),
    ] {
        step(
            &mut e,
            m as u64 + 1,
            InputKind::Frame {
                text: raw(m, b, a, "1000", 1),
            },
        );
    }
    for id in ["1B>2S>3S", "1B>4S>5S"] {
        let i = e.routes.iter().position(|r| r.id == id).unwrap();
        assert!(e.states[i].net_bps.unwrap() > 5.0);
    }
}
#[test]
fn cycle_bound_and_capacity_are_explicit() {
    let raw: Value =
        serde_json::from_str(include_str!("../review/hyperliquid_spot_snapshot.json")).unwrap();
    let mut cfg = Config::default();
    cfg.max_cycle_len = 3;
    let u = Universe::parse(&raw, &cfg).unwrap();
    assert_eq!(u.routes(&cfg).unwrap().len(), 28);
    cfg.max_cycles = 1;
    assert!(u.routes(&cfg).is_err());
}
#[test]
fn older_cross_channel_update_cannot_refresh_liquidity() {
    let cfg = config();
    let u = universe(&cfg);
    let mut b = Book::default();
    b.apply(
        &book::parse(&raw(0, "9.99", "10", "5", 20), &u, 1, 1)
            .unwrap()
            .unwrap(),
    );
    let older=json!({"channel":"bbo","data":{"coin":"@1","time":19,"bbo":[{"px":"9.99","sz":"5000"},{"px":"10","sz":"5000"}]}}).to_string();
    assert!(!b.apply(&book::parse(&older, &u, 2, 2).unwrap().unwrap()));
}
#[test]
fn subminimum_residual_is_preserved_as_inventory() {
    let mut e = ready();
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .clone();
    step(
        &mut e,
        p.arrival_ns - 1,
        InputKind::Frame {
            text: raw(0, "9.99", "10", "1", 2),
        },
    );
    step(&mut e, p.confirmation_ns + 500_000_000, InputKind::Clock);
    assert_eq!(e.accounts[0].balances[&0], Decimal::from(9990));
    assert_eq!(e.accounts[0].balances[&1], Decimal::ONE);
    assert!(e.accounts[0].paused.is_some());
}
#[test]
fn failed_unwind_retains_exposure_and_pauses_account() {
    let mut e = ready();
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .clone();
    step(
        &mut e,
        p.arrival_ns - 1,
        InputKind::Frame {
            text: raw(0, "9.99", "10", "2", 2),
        },
    );
    step(&mut e, p.confirmation_ns, InputKind::Clock);
    let unwind = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .clone();
    step(
        &mut e,
        unwind.arrival_ns - 1,
        InputKind::Frame {
            text: raw(0, "8", "10", "1000", 3),
        },
    );
    step(&mut e, unwind.confirmation_ns, InputKind::Clock);
    assert!(e.accounts[0].paused.is_some());
    assert_eq!(e.accounts[0].balances[&1], Decimal::from(2));
    assert_eq!(e.accounts[0].balances[&0], Decimal::from(9980));
}
#[test]
fn episode_end_has_no_grace_inflation() {
    let mut e = ready();
    let start = e.states.iter().find_map(|s| s.positive_since).unwrap();
    let ev = step(
        &mut e,
        1003,
        InputKind::Frame {
            text: raw(1, "1.9", "2.021", "1000", 2),
        },
    );
    let end = ev.iter().find(|x| x["type"] == "episode_ended").unwrap();
    assert_eq!(end["first_positive_ns"], start);
    assert_eq!(end["first_failure_ns"], 1003);
    assert_eq!(end["censored"], false);
    assert!(end["observed_span_ns"].as_u64().unwrap() < 1003);
}
#[test]
fn journal_limits_and_disk_errors_surface() {
    let root =
        std::env::temp_dir().join(format!("bellman-io-{}", bellman_arb::hyperliquid::utc_ns()));
    let mut cfg = config();
    cfg.record_limit_bytes = 64_000;
    cfg.rotate_bytes = 1000;
    let make = |name: &str| Manifest {
        format: 2,
        observer_only: false,
        run_id: name.into(),
        created_utc_ns: 0,
        config: cfg.clone(),
        universe: universe(&cfg),
        initial_accounts: None,
        source_version: "test".into(),
        cpu_quota: "test".into(),
        raw_metadata: None,
        paper_epoch: None,
        predecessor_run_id: None,
    };
    let j = Journal::open(&root, make("run-1")).unwrap();
    let mut e = ready();
    let x = input(
        &e,
        10,
        InputKind::Frame {
            text: "x".repeat(64_000),
        },
    );
    let ev = e.step(&x).unwrap();
    let _ = j.record(Record {
        input: x,
        completed_ns: 10,
        events: ev,
    });
    assert!(j.finish(json!({})).is_err());
    assert!(root.join("RECORDING_LIMIT_REACHED").exists());
    let j = Journal::open(&root, make("run-2")).unwrap();
    std::fs::create_dir(j.dir.join("final.json")).unwrap();
    assert!(j.finish(json!({})).is_err());
    let mut too_small = make("run-3");
    too_small.config.record_limit_bytes = 100;
    assert!(Journal::open(&root, too_small).is_err());
    assert!(root.join("RECORDING_LIMIT_REACHED").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn processing_delay_is_added_to_submission_and_replayed() {
    let cfg = config();
    let mut e = Engine::new(cfg.clone(), universe(&cfg), None).unwrap();
    step(&mut e, 0, InputKind::Open);
    step(
        &mut e,
        1,
        InputKind::Frame {
            text: raw(0, "9.99", "10", "1000", 1),
        },
    );
    step(
        &mut e,
        2,
        InputKind::Frame {
            text: raw(1, "2.02", "2.021", "1000", 1),
        },
    );
    let x = input(
        &e,
        3,
        InputKind::Frame {
            text: raw(2, "5", "5.001", "1000", 1),
        },
    );
    let mut events = e.step(&x).unwrap();
    e.complete_step(&x, 1_000_003, &mut events).unwrap();
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap();
    assert_eq!(p.submitted_ns, 1_000_003);
    assert_eq!(p.arrival_ns, 251_000_003);
    step(&mut e, 251_000_003, InputKind::Clock);
    step(&mut e, 551_000_003, InputKind::Clock);
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap();
    assert_eq!(
        p.submitted_ns, 551_000_003,
        "late confirmation must not backdate next submission"
    );
}

#[test]
fn hot_pipeline_matches_reference_and_replays() {
    for model in [2, 4, 5] {
        let cfg = config();
        let u = universe(&cfg);
        let mut live = Engine::new(cfg.clone(), u.clone(), None).unwrap();
        let mut reference = Engine::new(cfg.clone(), u.clone(), None).unwrap();
        live.model_version = model;
        reference.model_version = model;
        let mut hot = bellman_arb::hot::Core::new(&u, &live.routes, &cfg);
        let mut rates = Vec::with_capacity(live.routes.len());
        let root = std::env::temp_dir().join(format!(
            "bellman-hot-replay-{}",
            bellman_arb::hyperliquid::utc_ns()
        ));
        let j = Journal::open(
            &root,
            Manifest {
                format: model,
                observer_only: false,
                run_id: "run-1".into(),
                created_utc_ns: 0,
                config: cfg,
                universe: u.clone(),
                initial_accounts: None,
                source_version: "test".into(),
                cpu_quota: "test".into(),
                raw_metadata: None,
                paper_epoch: None,
                predecessor_run_id: None,
            },
        )
        .unwrap();
        let dir = j.dir.clone();
        let mut stream = vec![(10, InputKind::Open)];
        for (m, b, a) in [(0, "9.99", "10"), (1, "2.02", "2.021"), (2, "5", "5.001")] {
            stream.push((
                20 + m as u64 * 10,
                InputKind::Frame {
                    text: raw(m, b, a, "1000", 1),
                },
            ));
        }
        for ms in [250, 500, 750, 1000, 1250, 1500, 1750] {
            stream.push((ms * 1_000_000, InputKind::Clock));
        }
        stream.push((
            2_000_000_000,
            InputKind::Close {
                reason: "gap".into(),
            },
        ));
        for (now, kind) in stream {
            let mut x = input(&live, now, kind);
            x.hot_started_ns = now + 1;
            x.hot_done_ns = now + 2;
            x.process_ns = now + 3;
            hot.evaluate(
                bellman_arb::hot::normalize(&x.event, &u, x.generation, x.receipt_ns),
                x.hot_started_ns,
                &mut rates,
            );
            let mut a = live.step_hot(&x, &rates).unwrap();
            let mut b = reference.step(&x).unwrap();
            live.complete_step(&x, now + 4, &mut a).unwrap();
            reference.complete_step(&x, now + 4, &mut b).unwrap();
            assert_eq!(a, b);
            assert_eq!(
                serde_json::to_value(&live.states).unwrap(),
                serde_json::to_value(&reference.states).unwrap()
            );
            j.record(Record {
                input: x,
                completed_ns: now + 4,
                events: a,
            })
            .unwrap();
        }
        j.finish(live.report()).unwrap();
        let restored = bellman_arb::journal::replay(&dir, None, true).unwrap();
        assert_eq!(
            serde_json::to_value(live.accounts).unwrap(),
            serde_json::to_value(restored.accounts).unwrap()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

fn cleanup_engine(qty: &str) -> Engine {
    let cfg = Config {
        min_profit_bps: Decimal::from(10000),
        taker_fee_bps: Decimal::from(7),
        ..config()
    };
    let mut u = universe(&cfg);
    u.tokens.get_mut(&1).unwrap().sz_decimals = 2;
    let mut a = bellman_arb::paper::Account::new(250, &cfg, 0);
    a.balances.insert(0, Decimal::from(9000));
    a.balances.insert(1, dec(qty).unwrap());
    a.completed = 1;
    a.failed = 2;
    a.realized_usdc = Decimal::from(-1000);
    a.paused = Some("unwind_unavailable".into());
    a.upgrade(4, Some("old-model4".into()), 0);
    let mut e = Engine::new(cfg, u, Some(vec![a])).unwrap();
    e.model_version = 5;
    step(&mut e, 0, InputKind::Open);
    e
}

#[test]
fn model5_migration_cleanup_conserves_cash_and_has_no_new_profit() {
    let mut e = cleanup_engine("0.02880303");
    let events = step(
        &mut e,
        1,
        InputKind::Frame {
            text: bbo(0, "86", "0.02", "86.1", "1", 1),
        },
    );
    assert!(events.iter().any(|v| v["type"] == "residual_cleanup"));
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap()
        .clone();
    assert_eq!(p.order.qty, dec("0.02").unwrap());
    assert_eq!(p.order.limit, Decimal::from(86));
    assert_eq!(e.accounts[0].balances[&0], Decimal::from(9000));
    step(&mut e, 249_000_001, InputKind::Clock);
    assert!(
        !e.accounts[0]
            .attempt
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .arrived
    );
    step(&mut e, 250_000_001, InputKind::Clock);
    assert_eq!(e.accounts[0].balances[&0], Decimal::from(9000));
    // A later quote cannot improve the arrival fill.
    step(
        &mut e,
        251_000_001,
        InputKind::Frame {
            text: bbo(0, "90", "1", "91", "1", 2),
        },
    );
    step(&mut e, 500_000_001, InputKind::Clock);
    let a = &e.accounts[0];
    assert!(a.attempt.is_none() && a.paused.is_none() && a.entry_guard.is_none());
    assert_eq!(a.balances[&1], dec("0.00880303").unwrap());
    let cash = dec("1.72").unwrap() * (Decimal::ONE - dec("0.0007").unwrap());
    assert_eq!(a.balances[&0], Decimal::from(9000) + cash);
    let m = a.model5.as_ref().unwrap();
    assert_eq!(m.recovery_proceeds, cash);
    assert_eq!(m.adjusted_closed_profit, Decimal::ZERO);
    assert_eq!(
        (a.completed, a.failed, a.realized_usdc),
        (1, 2, Decimal::from(-1000))
    );
}

#[test]
fn model5_chunks_wait_for_replenishment_and_restart_preserves_retry() {
    let mut e = cleanup_engine("0.05880303");
    step(
        &mut e,
        1,
        InputKind::Frame {
            text: bbo(0, "86", "0.02", "86.1", "1", 1),
        },
    );
    step(&mut e, 250_000_001, InputKind::Clock);
    step(&mut e, 500_000_001, InputKind::Clock);
    assert!(e.accounts[0].attempt.as_ref().unwrap().pending.is_none());
    let before = serde_json::to_value(&e.accounts[0].shadow).unwrap();
    for at in [600_000_000, 700_000_000] {
        let ev = step(
            &mut e,
            at,
            InputKind::Frame {
                text: bbo(0, "86", "0.02", "86.1", "1", at),
            },
        );
        assert!(!ev.iter().any(|v| v["type"] == "submitted"));
    }
    assert_eq!(before, serde_json::to_value(&e.accounts[0].shadow).unwrap());
    e.accounts[0].interrupt("restart");
    assert!(e.accounts[0].paused.is_none());
    let bytes = serde_json::to_vec(&e.accounts[0]).unwrap();
    let saved: bellman_arb::paper::Account = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(bytes, serde_json::to_vec(&saved).unwrap());
    let ev = step(
        &mut e,
        800_000_000,
        InputKind::Frame {
            text: bbo(0, "86", "0.05", "86.1", "1", 800_000_000),
        },
    );
    assert!(ev.iter().any(|v| v["type"] == "submitted"));
    assert_eq!(
        e.accounts[0]
            .attempt
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .order
            .qty,
        dec("0.03").unwrap()
    );
    step(&mut e, 1_050_000_000, InputKind::Clock);
    step(&mut e, 1_300_000_000, InputKind::Clock);
    assert_eq!(e.accounts[0].balances[&1], dec("0.00880303").unwrap());
    assert!(e.accounts[0].attempt.is_none());
}

#[test]
fn model6_books_visible_fill_and_keeps_trading_where_model5_pauses() {
    for model in [5, 6] {
        let mut e = cleanup_engine("0.05880303");
        e.model_version = model;
        let frame = |bid: &str, size: &str, t: u64| InputKind::Frame {
            text: bbo(0, bid, size, "99", "100", t),
        };
        step(&mut e, 1, frame("86", "0.02", 1)); // cleanup sells 0.02 at limit 86
        // Before arrival the bid improves but shows less than the order: deeper,
        // unseen levels may or may not have filled the rest.
        step(&mut e, 100_000_000, frame("87", "0.01", 2));
        let arrived = step(&mut e, 250_000_001, InputKind::Clock);
        step(&mut e, 500_000_001, InputKind::Clock);
        let a = &e.accounts[0];
        if model == 5 {
            assert!(arrived.iter().any(|v| v["type"] == "unobservable"));
            assert!(a.paused.as_ref().unwrap().starts_with("unresolved"));
            continue;
        }
        assert!(arrived
            .iter()
            .any(|v| v["type"] == "arrived" && v["data"]["fill"]["unseen_remainder"] == true));
        let t = a.attempt.as_ref().unwrap();
        assert!(a.paused.is_none() && a.unobservable == 0 && t.tainted);
        assert_eq!(t.holdings[&1], dec("0.04880303").unwrap()); // only the visible 0.01 sold
        // Ample liquidity finishes the cleanup: counted as an assumption, never paused.
        let mut t = 600_000_000;
        for _ in 0..10 {
            step(&mut e, t, frame("86", "100", t)); // cleanup resubmits on new liquidity
            let Some(at) = e.deadline() else { break };
            step(&mut e, at, InputKind::Clock);
            t = at + 1;
        }
        let a = &e.accounts[0];
        assert!(a.attempt.is_none() && a.paused.is_none(), "{:?}", a.attempt);
        assert_eq!(a.model5.as_ref().unwrap().assumed_remainders, 1);
    }
}

#[test]
fn model5_unknown_cleanup_stays_unresolved_and_marks_only_guard_entry() {
    let mut e = cleanup_engine("0.00880303");
    assert_eq!(
        e.accounts[0].entry_guard.as_deref(),
        Some("residual_mark_unavailable")
    );
    step(
        &mut e,
        1,
        InputKind::Frame {
            text: bbo(0, "86", "1", "86.1", "1", 1),
        },
    );
    assert!(e.accounts[0].entry_guard.is_none());
    let mut e = cleanup_engine("0.02880303");
    step(
        &mut e,
        1,
        InputKind::Frame {
            text: bbo(0, "86", "1", "86.1", "1", 1),
        },
    );
    step(
        &mut e,
        100_000_000,
        InputKind::Close {
            reason: "gap".into(),
        },
    );
    step(&mut e, 250_000_001, InputKind::Clock);
    step(&mut e, 500_000_001, InputKind::Clock);
    assert_eq!(e.accounts[0].unobservable, 1);
    let held = e.accounts[0].attempt.as_ref().unwrap().holdings.clone();
    step(&mut e, 600_000_000, InputKind::Open);
    step(
        &mut e,
        600_000_001,
        InputKind::Frame {
            text: bbo(0, "86", "100", "86.1", "100", 2),
        },
    );
    assert!(e.accounts[0]
        .paused
        .as_ref()
        .unwrap()
        .starts_with("unresolved"));
    assert_eq!(held, e.accounts[0].attempt.as_ref().unwrap().holdings);
    assert_eq!(e.accounts[0].balances[&0], Decimal::from(9000));
}

#[test]
fn model5_pooled_estimates_are_shadow_private_and_charge_carried_inventory() {
    let mut e = ready();
    e.accounts[0].attempt = None;
    let r = e
        .routes
        .iter()
        .find(|r| r.funded_edges(&e.universe).unwrap()[0].market == 0)
        .unwrap();
    let carry = BTreeMap::from([(1, dec("0.09").unwrap())]);
    let shadow = serde_json::to_value(&e.accounts[0].shadow).unwrap();
    let p = quantity::pooled_plan(
        r,
        Decimal::from(100),
        &carry,
        &e.books,
        &e.universe,
        &e.config,
        e.now,
        Some(&e.accounts[0].shadow),
        5,
    )
    .unwrap();
    assert!(p.opening_inventory_debit > Decimal::ZERO);
    assert_eq!(p.estimate.profit, p.cash_profit - p.opening_inventory_debit);
    assert_eq!(shadow, serde_json::to_value(&e.accounts[0].shadow).unwrap());
    let first = &p.orders[0];
    let row = &e.books[first.edge.market].depth.as_ref().unwrap().levels[1][0];
    e.accounts[0].shadow.consume(first.edge, row.px, row.sz);
    assert!(quantity::pooled_plan(
        r,
        Decimal::from(100),
        &carry,
        &e.books,
        &e.universe,
        &e.config,
        e.now,
        Some(&e.accounts[0].shadow),
        5
    )
    .is_err());
    // A funding shortfall cannot silently shrink the planned next leg.
    assert!(quantity::reprice_planned(
        &p.orders[1],
        Decimal::ZERO,
        &e.books[p.orders[1].edge.market],
        &e.accounts[0].shadow,
        &e.universe,
        &e.config,
        e.now
    )
    .is_err());
}

#[test]
fn model5_retry_budget_requires_changed_liquidity_and_coarse_lots_stay_bounded() {
    let mut e = cleanup_engine("0.05880303");
    step(
        &mut e,
        1,
        InputKind::Frame {
            text: bbo(0, "86", "0.01", "86.1", "1", 1),
        },
    );
    step(&mut e, 250_000_001, InputKind::Clock);
    step(&mut e, 500_000_001, InputKind::Clock);
    // Exhaust a persisted opportunity allowance; identical frames cannot rearm it.
    let retry = e.accounts[0]
        .model5
        .as_mut()
        .unwrap()
        .retries
        .get_mut(&1)
        .unwrap();
    retry.submitted = 2;
    let events = step(
        &mut e,
        600_000_000,
        InputKind::Frame {
            text: bbo(0, "86", "0.01", "86.1", "1", 2),
        },
    );
    assert!(!events.iter().any(|v| v["type"] == "submitted"));
    assert_eq!(
        e.accounts[0].model5.as_ref().unwrap().retries[&1].submitted,
        2
    );
    let events = step(
        &mut e,
        700_000_000,
        InputKind::Frame {
            text: bbo(0, "86", "0.02", "86.1", "1", 3),
        },
    );
    assert!(events.iter().any(|v| v["type"] == "submitted"));
    assert_eq!(
        e.accounts[0].model5.as_ref().unwrap().retries[&1].submitted,
        1
    );
    for dp in [0, 2, 5] {
        e.universe.tokens.get_mut(&1).unwrap().sz_decimals = dp;
        let lot = Decimal::new(1, dp);
        let balances = BTreeMap::from([(1, lot * dec("0.9").unwrap())]);
        assert!(
            quantity::mark_sublots(&balances, &e.books, &e.universe, &e.config, e.now).all_dust
        );
        let balances = BTreeMap::from([(1, lot)]);
        assert!(
            !quantity::mark_sublots(&balances, &e.books, &e.universe, &e.config, e.now).all_dust
        );
    }
}

#[test]
fn model5_zero_fill_confirms_before_retry_and_pending_restart_never_refunds() {
    let mut e = cleanup_engine("0.02880303");
    e.config.quote_age_ms = 1000;
    e.config.depth_age_ms = 1000;
    step(
        &mut e,
        1,
        InputKind::Frame {
            text: bbo(0, "86", "1", "86.1", "1", 1),
        },
    );
    step(
        &mut e,
        249_000_001,
        InputKind::Frame {
            text: bbo(0, "85", "1", "86.1", "1", 2),
        },
    );
    step(&mut e, 250_000_001, InputKind::Clock);
    let p = e.accounts[0]
        .attempt
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .unwrap();
    assert_eq!(p.fill.as_ref().unwrap().qty, Decimal::ZERO);
    assert_eq!(
        p.fill.as_ref().unwrap().source.as_ref().unwrap().scope,
        "zero"
    );
    assert_eq!(p.submitted_ns, 1);
    step(&mut e, 499_000_001, InputKind::Clock);
    assert_eq!(
        e.accounts[0]
            .attempt
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .submitted_ns,
        1
    );
    step(&mut e, 500_000_001, InputKind::Clock);
    assert_eq!(
        e.accounts[0]
            .attempt
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .submitted_ns,
        500_000_001
    );
    step(&mut e, 750_000_001, InputKind::Clock);
    let mut saved: bellman_arb::paper::Account =
        serde_json::from_value(serde_json::to_value(&e.accounts[0]).unwrap()).unwrap();
    let before = serde_json::to_value(&saved.shadow).unwrap();
    saved.remap(&e.universe, &e.universe).unwrap();
    saved.interrupt("restart recording gap");
    saved.upgrade(5, Some("same-epoch".into()), 0);
    assert!(saved.deadline().is_none());
    assert_eq!(saved.balances[&0], Decimal::from(9000));
    assert_eq!(
        saved.attempt.as_ref().unwrap().holdings[&1],
        dec("0.02880303").unwrap()
    );
    assert_eq!(before, serde_json::to_value(&saved.shadow).unwrap());
    // The uninterrupted owner can release the independently confirmed proceeds.
    step(&mut e, 1_000_000_001, InputKind::Clock);
    assert!(e.accounts[0].attempt.is_none());
    assert_eq!(e.accounts[0].balances[&1], dec("0.00880303").unwrap());
    assert_eq!(e.accounts[0].balances[&0], dec("9001.69881").unwrap());
}

#[test]
fn v4_quantity_expiry_and_truncated_remainders_do_not_fabricate_fills() {
    let mut cfg = Config {
        l2_fast: true,
        ..Config::default()
    };
    let u = universe(&cfg);
    for buy in [true, false] {
        let edge = bellman_arb::market::Edge { market: 0, buy };
        let up = book::parse(&ladder(99, 100, 5, 1), &u, 1, 1)
            .unwrap()
            .unwrap();
        let mut book = Book::default();
        book.apply(&up);
        let mut shadow = Shadow::default();
        shadow.update_model(&up, Some(5), 4);
        let mut order = quantity::Order {
            edge,
            qty: Decimal::from(60),
            limit: Decimal::from(if buy { 105 } else { 94 }),
            budget: Decimal::from(10000),
            source: None,
        };
        assert!(quantity::execute_model(&order, &book, &u, &cfg, 1, Some(&mut shadow), 4).is_err());
        assert_eq!(
            shadow.available(edge, &up.observation.levels[usize::from(buy)][0]),
            Decimal::from(10)
        );
        order.limit = Decimal::from(if buy { 104 } else { 95 });
        assert_eq!(
            quantity::execute_model(&order, &book, &u, &cfg, 1, None, 4)
                .unwrap()
                .qty,
            Decimal::from(50)
        );
        let quote = bbo(0, "99", "2", "100", "2", 2);
        book.apply(&book::parse(&quote, &u, 2, 2).unwrap().unwrap());
        cfg.depth_age_ms = 10;
        assert!(book.execution_side(buy, 11_000_002, &cfg, None, 4).is_err());
        order.limit = Decimal::from(if buy { 99 } else { 100 });
        assert_eq!(
            quantity::execute_model(&order, &book, &u, &cfg, 11_000_002, None, 4)
                .unwrap()
                .qty,
            Decimal::ZERO
        );
        cfg.depth_age_ms = 1000;
    }
}

#[test]
fn ioc_precision_never_exceeds_adverse_bound() {
    let p = dec("1.23456").unwrap();
    assert!(quantity::limit_price(p, 3, true) <= p);
    assert!(quantity::limit_price(p, 3, false) >= p);
}

fn ladder(bid: i64, ask: i64, count: usize, time: u64) -> String {
    let rows = |buy: bool| {
        (0..count)
            .map(|i| json!({"px":(if buy {ask+i as i64}else{bid-i as i64}).to_string(),"sz":"10"}))
            .collect::<Vec<_>>()
    };
    json!({"channel":"l2Book","data":{"coin":"@1","time":time,"levels":[rows(false),rows(true)]}})
        .to_string()
}

#[test]
fn truncated_snapshots_preserve_consumed_liquidity_on_both_sides() {
    for count in [5, 20] {
        for buy in [false, true] {
            let cfg = Config {
                l2_fast: count == 5,
                ..config()
            };
            let mut e = Engine::new(cfg.clone(), universe(&cfg), None).unwrap();
            step(&mut e, 0, InputKind::Open);
            step(
                &mut e,
                1,
                InputKind::Frame {
                    text: ladder(99, 100, count, 1),
                },
            );
            let edge = bellman_arb::market::Edge { market: 0, buy };
            let price = Decimal::from(if buy {
                100 + count as i64 - 1
            } else {
                99 - count as i64 + 1
            });
            let level = book::Level {
                px: price,
                sz: Decimal::from(10),
            };
            e.accounts[0].shadow.consume(edge, price, Decimal::from(7));
            // The consumed worst level moves just outside the visible window.
            let hidden = if buy {
                ladder(98, 99, count, 2)
            } else {
                ladder(100, 101, count, 2)
            };
            step(&mut e, 2, InputKind::Frame { text: hidden });
            step(
                &mut e,
                3,
                InputKind::Frame {
                    text: ladder(99, 100, count, 3),
                },
            );
            assert_eq!(
                e.accounts[0].shadow.available(edge, &level),
                Decimal::from(3)
            );
            // A gap within the observed range is evidence of actual removal.
            let mut removed: Value = serde_json::from_str(&ladder(99, 100, count, 4)).unwrap();
            removed["data"]["levels"][usize::from(buy)][count - 1]["px"] = (price
                + if buy { Decimal::ONE } else { -Decimal::ONE })
            .to_string()
            .into();
            step(
                &mut e,
                4,
                InputKind::Frame {
                    text: removed.to_string(),
                },
            );
            step(
                &mut e,
                5,
                InputKind::Frame {
                    text: ladder(99, 100, count, 5),
                },
            );
            assert_eq!(
                e.accounts[0].shadow.available(edge, &level),
                Decimal::from(10)
            );
        }
    }
}

#[test]
fn fast_snapshot_replaces_old_deep_liquidity() {
    let cfg = Config {
        l2_fast: true,
        ..config()
    };
    let u = universe(&cfg);
    let mut b = Book::default();
    b.apply(
        &book::parse(&ladder(99, 100, 20, 1), &u, 1, 1)
            .unwrap()
            .unwrap(),
    );
    let edge = bellman_arb::market::Edge {
        market: 0,
        buy: true,
    };
    let order =
        quantity::prepare(edge, Decimal::from(6000), &b, &u, &cfg, 1, Decimal::ZERO).unwrap();
    b.apply(
        &book::parse(&ladder(99, 100, 5, 2), &u, 2, 2)
            .unwrap()
            .unwrap(),
    );
    assert_eq!(b.depth(2, &cfg).unwrap().levels[1].len(), 5);
    assert!(quantity::prepare(edge, Decimal::from(6000), &b, &u, &cfg, 2, Decimal::ZERO).is_err());
    let fill = quantity::execute(&order, &b, &u, &cfg, 2, None).unwrap();
    assert_eq!(fill.qty, Decimal::from(50));
    assert!(fill.qty < order.qty);
    assert_eq!(fill.spent, Decimal::from(5100));
}

#[test]
fn replay_preserves_legacy_shadow_model_and_uses_new_model_for_format_two() {
    let root = std::env::temp_dir().join(format!(
        "bellman-depth-model-{}",
        bellman_arb::hyperliquid::utc_ns()
    ));
    let cfg = config();
    let u = universe(&cfg);
    let mut initial = bellman_arb::paper::Account::new(250, &cfg, 0);
    let first = book::parse(&ladder(99, 100, 20, 1), &u, 1, 1)
        .unwrap()
        .unwrap();
    initial.shadow.update(&first);
    let edge = bellman_arb::market::Edge {
        market: 0,
        buy: true,
    };
    initial
        .shadow
        .consume(edge, Decimal::from(119), Decimal::from(7));
    for format in [1, 2] {
        let j = Journal::open(
            &root,
            Manifest {
                format,
                observer_only: false,
                run_id: format!("run-{format}"),
                created_utc_ns: 0,
                config: cfg.clone(),
                universe: u.clone(),
                initial_accounts: Some(vec![initial.clone()]),
                source_version: "test".into(),
                cpu_quota: "test".into(),
                raw_metadata: None,
                paper_epoch: None,
                predecessor_run_id: None,
            },
        )
        .unwrap();
        let dir = j.dir.clone();
        for (i, event) in [
            InputKind::Open,
            InputKind::Frame {
                text: ladder(98, 99, 20, 2),
            },
            InputKind::Frame {
                text: ladder(99, 100, 20, 3),
            },
        ]
        .into_iter()
        .enumerate()
        {
            let n = i as u64 + 1;
            j.record(Record {
                input: Input {
                    sequence: n,
                    generation: 1,
                    receipt_ns: n,
                    receipt_utc_ns: n,
                    process_ns: n,
                    hot_started_ns: 0,
                    hot_done_ns: 0,
                    event,
                },
                completed_ns: n,
                events: vec![],
            })
            .unwrap();
        }
        j.finish(json!({})).unwrap();
        let e = bellman_arb::journal::replay(&dir, None, true).unwrap();
        let visible = e.accounts[0].shadow.available(
            edge,
            &book::Level {
                px: Decimal::from(119),
                sz: Decimal::from(10),
            },
        );
        assert_eq!(visible, Decimal::from(if format == 1 { 10 } else { 3 }));
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// Model 7 sizing fixes, with the numbers from the 2026-11-07 GPT-6 Pro review.
#[test]
fn model7_plans_on_shadow_depth_keeps_affordable_lots_and_clamps_trims() {
    let cfg = Config {
        slippage_bps: Decimal::from(2),
        ..config()
    };
    // A trades in whole units, B in 0.01.
    let u = Universe::parse(&json!({"tokens":[
    {"index":0,"name":"USDC","tokenId":"usd","szDecimals":8,"weiDecimals":8},
    {"index":1,"name":"A","tokenId":"a","szDecimals":0,"weiDecimals":8},
    {"index":2,"name":"B","tokenId":"b","szDecimals":2,"weiDecimals":8}],
    "universe":[{"index":1,"name":"@1","tokens":[1,0]},{"index":2,"name":"@2","tokens":[1,2]},{"index":3,"name":"@3","tokens":[2,0]}]}),&cfg).unwrap();
    let l2 = |m: usize, bids: &[(&str, &str)], asks: &[(&str, &str)]| {
        let side = |v: &[(&str, &str)]| v.iter().map(|(px, sz)| json!({"px":px,"sz":sz})).collect::<Vec<_>>();
        json!({"channel":"l2Book","data":{"coin":format!("@{}",m+1),"time":1,"levels":[side(bids),side(asks)]}}).to_string()
    };
    let load = |frames: &[String]| {
        let (mut books, mut shadow) = ((0..3).map(|_| Book::default()).collect::<Vec<_>>(), Shadow::default());
        for f in frames {
            let up = book::parse(f, &u, 1, 1).unwrap().unwrap();
            assert!(books[up.market].apply(&up));
            shadow.update(&up);
        }
        (books, shadow)
    };
    let route = |edges: [(usize, bool); 3]| {
        let routes = u.routes(&cfg).unwrap();
        routes.into_iter().find(|r| r.edges.iter().all(|e| edges.contains(&(e.market, e.buy)))).unwrap()
    };
    let buy_a = bellman_arb::market::Edge { market: 0, buy: true };
    let now = 1_000;

    // #2: 100 USDC against asks 9 @ 10 and 1 @ 100. The sliver at 100 set a 100.02 limit and
    // floored the whole buy to zero; model 7 buys the 9 affordable at 10.002.
    let (books, _) = load(&[l2(0, &[("9.9", "100")], &[("10", "9"), ("100", "1")])]);
    let prepare = |model| quantity::prepare_model(buy_a, Decimal::from(100), &books[0], &u, &cfg, now, cfg.slippage_bps, model);
    assert!(prepare(6).unwrap_err().to_string().contains("below_lot"));
    let o = prepare(7).unwrap();
    assert_eq!((o.qty, o.limit), (Decimal::from(9), dec("10.002").unwrap()));

    // #1: this account already took the 99.99 ask. Model 6 planned on it and then failed its own
    // repricing on the unchanged book; model 7 plans on what is left and reprices identically.
    let (books, mut shadow) = load(&[
        l2(0, &[("99.9", "10")], &[("99.99", "5"), ("100", "5")]),
        l2(1, &[("20", "100")], &[("20.01", "100")]),
        l2(2, &[("5", "1000")], &[("5.001", "1000")]),
    ]);
    shadow.consume(buy_a, dec("99.99").unwrap(), Decimal::from(5));
    let start = Decimal::from(2) * quantity::limit_price(dec("99.99").unwrap() * dec("1.0002").unwrap(), 0, true);
    let forward = route([(0, true), (1, false), (2, false)]);
    let plan = |model| quantity::pooled_plan(&forward, start, &BTreeMap::new(), &books, &u, &cfg, now, Some(&shadow), model);
    let reprice = |o: &quantity::Order| quantity::reprice_planned(o, start, &books[0], &shadow, &u, &cfg, now);
    let old = plan(6).unwrap();
    assert!(reprice(&old.orders[0]).unwrap_err().to_string().contains("planned_funding_shortfall"));
    let new = plan(7).unwrap();
    assert_eq!(reprice(&new.orders[0]).unwrap().limit, new.orders[0].limit);

    // #3: carried B covers most of the second leg, so the first buy trims to 1.53 B (7.65 USDC).
    // Model 6 rejected the whole route; model 7 keeps the smallest lot meeting 10 USDC.
    let reverse = route([(2, true), (1, true), (0, false)]);
    let carry = BTreeMap::from([(2, dec("38.5").unwrap())]);
    let plan = |model| quantity::pooled_plan(&reverse, Decimal::from(100), &carry, &books, &u, &cfg, now, Some(&shadow), model);
    assert!(plan(6).unwrap_err().to_string().contains("minimum_notional"));
    let first = plan(7).unwrap().orders[0].clone();
    assert!(first.qty < Decimal::from(19) && first.qty * first.limit >= Decimal::from(10));
    assert!((first.qty - dec("0.01").unwrap()) * first.limit < Decimal::from(10));
}

#[test]
fn local_ioc_rechecks_entry_and_funds_cleanup_only_after_confirmation() {
    use bellman_arb::config::LocalTiming;
    let cfg = Config { local_timing: Some(LocalTiming::measured(50)), ..config() };
    let setup = || {
        let mut e = Engine::new(cfg.clone(), universe(&cfg), None).unwrap();
        e.model_version = 9;
        step(&mut e, 0, InputKind::Open);
        for (m,b,a) in [(0,"9.99","10"),(1,"2.02","2.021"),(2,"5","5.001")] {
            step(&mut e, m as u64 + 1, InputKind::Frame{text:raw(m,b,a,"1000",1)});
        }
        assert!(e.accounts[0].attempt.is_none());
        e
    };
    let mut expired = setup();
    step(&mut expired, 10, InputKind::Frame{text:raw(1,"1.99","2.10","1000",2)});
    let check = expired.deadline().unwrap();
    let rejected = step(&mut expired, check, InputKind::Clock);
    assert!(rejected.iter().any(|v| v["type"]=="entry_check_expired"));
    assert!(expired.accounts[0].attempt.is_none());

    let mut e = setup();
    let check = e.deadline().unwrap();
    let input = input(&e,check,InputKind::Clock);
    let mut events = e.step(&input).unwrap();
    e.complete_step(&input,check+123,&mut events).unwrap();
    let arrival = e.deadline().unwrap();
    assert_eq!(arrival,check+123+250_000_000);
    let update = |size,time| InputKind::Frame{text:raw(0,"9.99","10",size,time)};
    step(&mut e,arrival-1,update("6",2));
    // Later data cannot enlarge this 3-lot fill. It arrives on the same engine step.
    let filled = step(&mut e,arrival+1,update("6",3));
    let fill = &filled.iter().find(|v| v["type"]=="arrived").unwrap()["data"]["fill"];
    assert_eq!(dec(fill["qty"].as_str().unwrap()).unwrap(), Decimal::from(3));
    assert_eq!(fill["source"]["price_receipt_ns"], arrival-1);
    let a = &e.accounts[0];
    let attempt = a.attempt.as_ref().unwrap();
    let pending = attempt.pending.as_ref().unwrap();
    assert!(!attempt.holdings.contains_key(&1) || attempt.holdings[&1] == Decimal::ZERO);
    let confirm = pending.confirmation_ns;
    assert_eq!(confirm,check+123+cfg.local_timing.as_ref().unwrap().confirmation_delay_ms(0)*1_000_000);
    let restored: bellman_arb::paper::Account = serde_json::from_value(serde_json::to_value(a).unwrap()).unwrap();
    assert_eq!(restored.deadline(),Some(confirm));
    let repeat = quantity::execute_model(&pending.order,&e.books[0],&e.universe,&cfg,arrival+1,Some(&mut restored.shadow.clone()),9).unwrap();
    assert_eq!(repeat.qty,Decimal::ZERO);
    e.accounts[0] = restored;
    assert!(step(&mut e,confirm-1,InputKind::Clock).iter().all(|v| v["type"]!="submitted"));
    let events = step(&mut e,confirm,InputKind::Clock);
    assert!(events.iter().any(|v| v["type"]=="confirmed"));
    let cleanup = &events.iter().find(|v| v["type"]=="submitted").unwrap()["data"]["order"];
    assert_eq!(cleanup["edge"]["buy"],false);
    assert_eq!(dec(cleanup["qty"].as_str().unwrap()).unwrap(), Decimal::from(3));
}

#[test]
fn model8_skips_entries_whose_first_book_expires_before_arrival() {
    // 2026-11-08: a 250 ms account entered on an 830 ms old book with a 1000 ms limit;
    // no newer frame came, the arrival fill was unknowable and the account froze for good.
    for model in [7, 8] {
        let cfg = Config {
            quote_age_ms: 1000,
            depth_age_ms: 1000,
            ..config()
        };
        let mut e = Engine::new(cfg.clone(), universe(&cfg), None).unwrap();
        e.model_version = model;
        for a in &mut e.accounts {
            a.upgrade(5, None, 0);
        }
        step(&mut e, 0, InputKind::Open);
        let frame = |m: usize, b: &str, a: &str, t: u64| InputKind::Frame {
            text: raw(m, b, a, "1000", t),
        };
        step(&mut e, 1, frame(0, "9.99", "10", 1)); // first-leg book, then quiet
        step(&mut e, 800_000_000, frame(1, "2.02", "2.021", 2));
        let decided = step(&mut e, 800_000_001, frame(2, "5", "5.001", 3));
        let entered = decided.iter().any(|v| v["type"] == "submitted");
        if model == 7 {
            assert!(entered);
            let arrival = e.deadline().unwrap(); // 1.05 s: the book is 1.05 s old
            let ev = step(&mut e, arrival, InputKind::Clock);
            assert!(ev.iter().any(|v| v["type"] == "unobservable"));
            let confirmation = e.deadline().unwrap();
            step(&mut e, confirmation, InputKind::Clock);
            assert!(e.accounts[0].paused.as_ref().unwrap().starts_with("unresolved"));
            continue;
        }
        assert!(!entered, "model 8 must not enter on a book stale at arrival");
        assert!(e.accounts[0].attempt.is_none() && e.accounts[0].paused.is_none());
        // A fresh first-leg frame makes the same route enterable again.
        let ev = step(&mut e, 900_000_000, frame(0, "9.99", "10", 4));
        assert!(ev.iter().any(|v| v["type"] == "submitted"));
    }
}

// Model 10: no unknowable fill may freeze an account. Each test shows the old freeze where
// there was one, and ends on liveness: the attempt is over and trading can resume.
fn l2(m: usize, bid: &str, ask: &str, t: u64) -> InputKind {
    InputKind::Frame {
        text: raw(m, bid, ask, "1000", t),
    }
}
/// A/B (leg 2), A/USDC (leg 1), then B/USDC (leg 3) at the given receipt times.
fn books(e: &mut Engine, at: [u64; 3], t: u64) -> Vec<Value> {
    let quotes = [(1, "2.02", "2.021"), (0, "9.99", "10"), (2, "5", "5.001")];
    quotes
        .into_iter()
        .zip(at)
        .flat_map(|((m, b, a), at)| step(e, at, l2(m, b, a, t)))
        .collect()
}
fn entered(cfg: Config, model: u32, leg2_at: u64) -> Engine {
    let mut e = Engine::new(cfg.clone(), universe(&cfg), None).unwrap();
    e.model_version = model;
    for a in &mut e.accounts {
        a.upgrade(5, None, 0);
    }
    step(&mut e, 0, InputKind::Open);
    let ev = books(&mut e, [leg2_at, 700_000_000, 700_000_001], 1);
    assert!(ev.iter().any(|v| v["type"] == "submitted"));
    e
}
fn settle(e: &mut Engine) -> Vec<Value> {
    let mut ev = Vec::new();
    while let Some(d) = e.deadline() {
        ev.extend(step(e, d, InputKind::Clock));
    }
    ev
}

#[test]
fn model10_holds_a_later_leg_until_its_book_is_fresh_on_arrival() {
    // 2026-11-23: the 500 ms account sent leg 3 on a 910 ms old book and froze for good.
    let cfg = Config {
        quote_age_ms: 1000,
        depth_age_ms: 1000,
        ..config()
    };
    for (model, refresh) in [(9, true), (10, true), (10, false)] {
        let mut e = entered(cfg.clone(), model, 300_000_000); // leg-2 book, then quiet
        step(&mut e, 950_000_001, InputKind::Clock); // leg 1 fills
        // Confirmed at 1.2 s: the leg-2 book is 900 ms old, 1150 ms on arrival.
        let ev = step(&mut e, 1_200_000_001, InputKind::Clock);
        assert_eq!(ev.iter().any(|v| v["type"] == "submitted"), model == 9);
        assert!(!ev.iter().any(|v| v["type"] == "cleanup_started"));
        if model == 10 {
            // The refreshing frame submits the held leg; without one, the hold ends when
            // the book passes the age limit itself and cleanup sells A.
            let (ev, next) = if refresh {
                (step(&mut e, 1_300_000_000, l2(1, "2.02", "2.021", 2)), "submitted")
            } else {
                (step(&mut e, 1_300_000_001, InputKind::Clock), "cleanup_started")
            };
            assert!(ev.iter().any(|v| v["type"] == next));
            if refresh {
                step(&mut e, 1_700_000_000, l2(2, "5", "5.001", 2));
            }
        }
        settle(&mut e);
        let a = &e.accounts[0];
        if model == 9 {
            assert!(a.paused.as_ref().unwrap().starts_with("unresolved"));
            continue;
        }
        assert!(a.attempt.is_none() && a.paused.is_none());
        assert_eq!((a.completed, a.failed), if refresh { (1, 0) } else { (0, 1) });
    }
}

#[test]
fn model10_holds_cleanup_until_its_book_is_fresh_on_arrival() {
    // 2026-11-23: the 250 ms account sent a cleanup sell on a 783 ms old book and froze.
    for model in [9, 10] {
        let mut e = cleanup_engine("0.05880303");
        e.model_version = model;
        e.config.quote_age_ms = 600;
        e.config.depth_age_ms = 600;
        let quote = |size: &str, t: u64| InputKind::Frame {
            text: bbo(0, "86", size, "86.1", "1", t),
        };
        step(&mut e, 1, quote("0.02", 1));
        step(&mut e, 100_000_000, quote("0.05", 2));
        step(&mut e, 250_000_001, InputKind::Clock); // 0.02 fills
        // Confirmed at 500 ms: the book is 400 ms old, 650 ms on the next arrival.
        let ev = step(&mut e, 500_000_001, InputKind::Clock);
        assert_eq!(ev.iter().any(|v| v["type"] == "submitted"), model == 9);
        if model == 10 {
            let ev = step(&mut e, 800_000_000, quote("0.05", 3));
            assert!(ev.iter().any(|v| v["type"] == "submitted"));
        }
        settle(&mut e);
        let a = &e.accounts[0];
        if model == 9 {
            assert!(a.paused.as_ref().unwrap().starts_with("unresolved"));
            continue;
        }
        assert!(a.attempt.is_none() && a.paused.is_none());
        assert_eq!(a.balances[&1], dec("0.00880303").unwrap());
    }
}

#[test]
fn model10_assumes_cancel_when_the_book_is_wiped_before_arrival() {
    let mut e = entered(config(), 10, 1);
    let p = e.accounts[0].attempt.as_ref().unwrap().pending.clone().unwrap();
    let close = InputKind::Close {
        reason: "test disconnect".into(),
    };
    step(&mut e, p.arrival_ns - 1, close);
    let ev = step(&mut e, p.arrival_ns, InputKind::Clock);
    assert!(ev.iter().any(|v| v["type"] == "assumed_cancelled"));
    step(&mut e, p.confirmation_ns, InputKind::Clock);
    let a = &e.accounts[0];
    assert!(a.attempt.is_none() && a.paused.is_none());
    assert_eq!((a.balances[&0], a.failed), (Decimal::from(10000), 0));
    assert_eq!(a.model5.as_ref().unwrap().assumed_cancellations, 1);
    step(&mut e, 2_000_000_000, InputKind::Open);
    let ev = books(&mut e, [2_000_000_001, 2_000_000_002, 2_000_000_003], 2);
    assert!(ev.iter().any(|v| v["type"] == "reserved"));
}

#[test]
fn model10_restart_settles_in_flight_orders_on_the_new_clock() {
    // Models 5 and 7 froze every account with an order in flight: "restart recording gap".
    for arrived in [false, true] {
        let mut e = entered(config(), 10, 1);
        if arrived {
            let d = e.deadline().unwrap();
            step(&mut e, d, InputKind::Clock);
        }
        // Restore as `main` does, from a JSON snapshot such as `status.json`.
        let u = e.universe.clone();
        let mut a: bellman_arb::paper::Account =
            serde_json::from_value(serde_json::to_value(&e.accounts[0]).unwrap()).unwrap();
        a.remap(&u, &u).unwrap();
        a.settle_interrupted(&u).unwrap();
        a.interrupt("restart recording gap");
        a.upgrade(11, None, 0);
        assert!(a.paused.is_none() && a.deadline().is_none());
        let cancelled = a.model5.as_ref().unwrap().assumed_cancellations;
        assert_eq!(cancelled, u64::from(!arrived));
        // The new segment's clock starts again at zero.
        let mut e = Engine::new(config(), u, Some(vec![a])).unwrap();
        e.model_version = 10;
        step(&mut e, 0, InputKind::Open);
        let mut ev = books(&mut e, [1, 2, 3], 1);
        ev.extend(settle(&mut e));
        let a = &e.accounts[0];
        assert!(ev.iter().any(|v| v["type"] == "reserved"), "trading resumes");
        assert!(a.attempt.is_none() && a.paused.is_none() && a.completed == 1);
    }
}

#[test]
fn delisted_tokens_are_written_off_at_restart_and_trading_resumes() {
    // Before, any held or referenced token missing from new metadata blocked every restart.
    let mut e = entered(config(), 10, 1);
    for _ in 0..2 {
        let d = e.deadline().unwrap();
        step(&mut e, d, InputKind::Clock); // leg 1 arrives and confirms: the attempt holds A
    }
    let old = e.universe.clone();
    let mut a = e.accounts[0].clone();
    assert!(a.attempt.as_ref().unwrap().holdings[&1] > Decimal::ZERO);
    a.balances.insert(2, dec("0.001").unwrap()); // dust of B
    let mut delisted = old.clone(); // B and both of its markets vanish
    delisted.tokens.remove(&2);
    delisted.markets.truncate(1);
    a.remap(&old, &delisted).unwrap();
    assert!(a.attempt.is_none() && a.paused.is_none() && !a.balances.contains_key(&2));
    let off = &a.model5.as_ref().unwrap().written_off;
    assert_eq!(off[&old.tokens[&2].name], dec("0.001").unwrap());
    // A token left without a subscribed USDC market is written off the same way.
    let mut unsellable = a.clone();
    unsellable.write_off_unsellable(&|t| t != 1, &old);
    assert!(!unsellable.balances.contains_key(&1));
    // A sellable remainder is sold by the inherited cleanup, then trading resumes.
    let mut e = Engine::new(config(), old, Some(vec![a])).unwrap();
    e.model_version = 10;
    step(&mut e, 0, InputKind::Open);
    let mut ev = books(&mut e, [1, 2, 3], 1);
    ev.extend(settle(&mut e));
    let at = |k: &str| ev.iter().position(|v| v["type"] == k).unwrap();
    assert!(at("residual_cleanup") < at("reserved"), "A is sold, then trading resumes");
    assert!(e.accounts[0].attempt.is_none() && e.accounts[0].paused.is_none());
}

#[test]
fn model11_ages_a_hub_resent_book_from_the_hub_receipt() {
    // The hub resends its cached book on each subscribe: after a reconnect an 18-minute-old
    // book looked just received (2026-11-26 tape; GPT-6.2 review 2026-11-29).
    let cfg = Config { quote_age_ms: 1000, depth_age_ms: 1000, ..config() };
    let now = 10_000_000_000;
    for (model, in_hub_ms, fresh) in [(10, 5000, true), (11, 5000, false), (11, 1, true)] {
        let mut e = Engine::new(cfg.clone(), universe(&cfg), None).unwrap();
        e.model_version = model;
        step(&mut e, 0, InputKind::Open);
        let mut frame: Value = serde_json::from_str(&raw(0, "9.99", "10", "1000", 1)).unwrap();
        // `input` stamps receipt UTC at now + 1 s.
        frame["_hub"] = json!({"received_ns": now + 1_000_000_000 - in_hub_ms * 1_000_000});
        step(&mut e, now, InputKind::Frame { text: frame.to_string() });
        assert_eq!(e.books[0].top(now, &e.config).is_some(), fresh, "model {model}, {in_hub_ms} ms in hub");
    }
}

#[test]
fn model12_skips_an_entry_whose_bailout_would_lose_too_much() {
    // 2026-11-30: a partial first fill on a 0.41 / 1.74 book went to cleanup, which sold at
    // the bid and lost 17.91 of 25 USDC. Here leg 1 buys A at 10 while its bid is 5.
    for model in [11, 12] {
        let cfg = config();
        let mut e = Engine::new(cfg.clone(), universe(&cfg), None).unwrap();
        e.model_version = model;
        for a in &mut e.accounts {
            a.upgrade(5, None, 0);
        }
        step(&mut e, 0, InputKind::Open);
        step(&mut e, 1, l2(1, "2.02", "2.021", 1));
        step(&mut e, 2, l2(2, "5", "5.001", 1));
        let decided = step(&mut e, 3, l2(0, "5", "10", 1));
        let entered = decided.iter().any(|v| v["type"] == "submitted");
        assert_eq!(entered, model == 11, "model {model}");
        if model == 12 {
            assert!(e.accounts[0].attempt.is_none() && e.accounts[0].paused.is_none());
            // The same route with a tight first-leg book is entered, and reports its bound.
            let ev = step(&mut e, 4, l2(0, "9.99", "10", 2));
            let reserved = ev.iter().find(|v| v["type"] == "reserved").unwrap();
            let bps = dec(reserved["data"]["bailout_loss_bps"].as_str().unwrap()).unwrap();
            assert_eq!(bps, Decimal::from(10), "bought at 10, bid 9.99, no fee");
            assert!(ev.iter().any(|v| v["type"] == "submitted"));
        }
    }
}

#[test]
fn model12_cleans_up_a_later_leg_repriced_far_below_plan() {
    // 2026-11-21: leg 3 sold HYPE at 55.10, 0.4 s after leg 2 bought it at 58.69, into a hole
    // in the HYPE/USDT0 book, and lost 631 bps while HYPE/USDC still bid 58.86. Here the
    // leg-2 bid falls 6% after entry while A/USDC still bids 9.99. With the bid unchanged,
    // model 12 must send every leg and complete the route.
    for (model, leg2_bid, change) in [(11, "1.9", "-5"), (12, "1.9", "-0.1"), (12, "2.02", "1")] {
        let mut e = entered(config(), model, 1);
        step(&mut e, 800_000_000, l2(1, leg2_bid, "2.021", 2));
        let ev = settle(&mut e);
        let moved = |v: &&Value| v["type"] == "order_rejected" && v["data"]["reason"] == "planned_price_moved";
        assert_eq!(ev.iter().any(|v| moved(&v)), model == 12 && leg2_bid == "1.9", "model {model} {leg2_bid}");
        let a = &e.accounts[0];
        assert!(a.attempt.is_none() && a.paused.is_none());
        assert_eq!((a.completed, a.failed), if leg2_bid == "2.02" { (1, 0) } else { (0, 1) });
        assert_eq!(a.balances[&e.universe.usdc] - Decimal::from(10000), dec(change).unwrap(), "model {model} {leg2_bid}");
    }
}

#[test]
fn model11_hot_path_does_not_enter_on_a_hub_resent_book() {
    // Production enters through `step_hot`, whose screen still sees the resent book as fresh.
    let cfg = Config { quote_age_ms: 1000, depth_age_ms: 1000, ..config() };
    let u = universe(&cfg);
    for (in_hub_ms, enters) in [(5000, false), (1, true)] {
        let mut e = Engine::new(cfg.clone(), u.clone(), None).unwrap();
        e.model_version = 11;
        for a in &mut e.accounts {
            a.upgrade(5, None, 0);
        }
        let mut hot = bellman_arb::hot::Core::new(&u, &e.routes, &cfg);
        let mut rates = Vec::with_capacity(e.routes.len());
        let base = 10_000_000_000; // hub receipts below must not underflow
        let mut stream = vec![(base, InputKind::Open)];
        for (m, b, a) in [(0, "9.99", "10"), (1, "2.02", "2.021"), (2, "5", "5.001")] {
            let now = base + 10 + m as u64 * 10;
            let mut frame: Value = serde_json::from_str(&raw(m, b, a, "1000", 1)).unwrap();
            frame["_hub"] = json!({"received_ns": now + 1_000_000_000 - in_hub_ms * 1_000_000});
            stream.push((now, InputKind::Frame { text: frame.to_string() }));
        }
        let mut events = vec![];
        for (now, kind) in stream {
            let mut x = input(&e, now, kind);
            (x.hot_started_ns, x.hot_done_ns, x.process_ns) = (now + 1, now + 2, now + 3);
            hot.evaluate(bellman_arb::hot::normalize(&x.event, &u, x.generation, x.receipt_ns), x.hot_started_ns, &mut rates);
            let mut ev = e.step_hot(&x, &rates).unwrap();
            e.complete_step(&x, now + 4, &mut ev).unwrap();
            events.extend(ev);
        }
        assert_eq!(events.iter().any(|v| v["type"] == "reserved"), enters, "{in_hub_ms} ms in hub");
    }
}

#[test]
fn restart_delisting_keeps_an_observed_fill_and_books_its_cash() {
    // GPT-6.2 review 2026-11-29: dropping the attempt refunded USDC already spent on leg 1,
    // and the dropped attempt's cash never reached `cash_change`.
    let mut e = entered(config(), 10, 1);
    let d = e.deadline().unwrap();
    step(&mut e, d, InputKind::Clock); // leg 1 arrives: fill observed, not yet confirmed
    let old = e.universe.clone();
    let mut a = e.accounts[0].clone();
    let p = a.attempt.as_ref().unwrap().pending.as_ref().unwrap();
    assert!(p.arrived && p.fill.is_some());
    let mut delisted = old.clone(); // B and both of its markets vanish; leg 1 (A/USDC) survives
    delisted.tokens.remove(&2);
    delisted.markets.truncate(1);
    a.remap(&old, &delisted).unwrap();
    assert!(a.attempt.is_none() && a.paused.is_none());
    assert!(a.balances[&1] > Decimal::ZERO, "the bought A is kept, not refunded as USDC");
    let m = a.model5.as_ref().unwrap();
    assert_eq!(m.cash_change, a.balances[&0] - m.opening_cash);
}
