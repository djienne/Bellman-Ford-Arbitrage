//! Offline comparison with the September local-order journals. Never opens a network connection.
use anyhow::{ensure, Context, Result};
use bellman_arb::{
    book::{self, Book},
    config::{dec, LocalTiming},
    engine::InputKind,
    journal::{Manifest, Record},
    quantity::{execute_model, Order},
};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

fn journal(dir: &Path) -> Result<Vec<Value>> {
    BufReader::new(File::open(dir.join("execution.jsonl"))?)
        .lines()
        .map(|line| Ok(serde_json::from_str(&line?)?))
        .collect()
}
fn ns(row: &Value, key: &str) -> Result<u64> {
    row[key].as_u64().with_context(|| format!("missing {key}"))
}
fn rounded_ms(ns: u64) -> u64 {
    (ns + 500_000) / 1_000_000
}

fn main() -> Result<()> {
    let root = Path::new("runs/live");
    let profile = LocalTiming::measured(100);
    let train = journal(&root.join(&profile.session))?;
    let mut calibration = Vec::new();
    let mut checks = Vec::new();
    let mut previous_cycle = None;
    let mut cleanup = false;
    let mut classes = Vec::new();
    for row in &train {
        let at = ns(row, "at_ns")?;
        match row["type"].as_str() {
            Some("live_preflight") => previous_cycle = None,
            Some("unwind_started") => cleanup = true,
            Some("cycle_completed") => previous_cycle = Some(at),
            Some("entry_estimate") => {
                if let Some(end) = previous_cycle.take() {
                    checks.push(rounded_ms(at - end));
                }
            }
            Some("confirmed_order_and_balances") => {
                let o = row["data"]["orders"].as_array().context("orders")?.last().context("order")?;
                let reply = train
                    .iter()
                    .find(|r| r["type"] == "submission_response" && r["data"]["cloid"] == o["cloid"])
                    .context("reply")?;
                let intent = train
                    .iter()
                    .find(|r| {
                        r["type"] == "durable_order_intent"
                            && r["data"]["orders"]
                                .as_array()
                                .and_then(|a| a.last())
                                .is_some_and(|i| i["cloid"] == o["cloid"])
                    })
                    .context("intent")?;
                ensure!(
                    ns(o, "submitted_ns")? <= ns(intent, "at_ns")?
                        && ns(intent, "at_ns")? <= ns(&reply["data"], "sent_ns")?
                        && ns(&reply["data"], "sent_ns")? <= ns(&reply["data"], "received_ns")?
                        && ns(&reply["data"], "received_ns")? <= at,
                    "invalid order clock sequence"
                );
                let ms = rounded_ms(at - ns(o, "submitted_ns")?);
                let class = if cleanup {
                    "recovery cleanup"
                } else if o["alo"] == true {
                    "post-only cancel"
                } else if reply["data"]["discarded_for_test"] == true {
                    "lost-response probe"
                } else if o["trades"].as_array().context("trades")?.is_empty() {
                    "noncrossing IOC"
                } else {
                    calibration.push(ms);
                    "forward IOC"
                };
                classes.push(json!({"class":class,"prepared_to_terminal_ms":ms}));
            }
            _ => {}
        }
    }
    ensure!(
        calibration == profile.confirmation_ms && checks == profile.entry_check_ms,
        "profile differs from training journals: {calibration:?}, {checks:?}"
    );
    let dir = root.join("spot-residual-20260930-153531");
    let held = journal(&dir)?;
    let tape = dir.join("market/run-1790782575779641033");
    let mut m: Manifest = serde_json::from_reader(BufReader::new(File::open(tape.join("manifest.json"))?))?;
    m.config.local_timing = Some(profile.clone());
    let frames: Vec<Record> = BufReader::new(File::open(tape.join("events-00000.jsonl"))?)
        .lines()
        .map(|line| -> Result<_> { Ok(serde_json::from_str(&line?)?) })
        .collect::<Result<_>>()?;
    let mut orders = Vec::new();
    let (mut old_error, mut new_error) = (0u64, 0u64);
    for end in held.iter().filter(|r| r["type"] == "confirmed_order_and_balances") {
        let o = end["data"]["orders"].as_array().context("orders")?.last().context("order")?;
        let response = held
            .iter()
            .find(|r| r["type"] == "submission_response" && r["data"]["cloid"] == o["cloid"])
            .context("response")?;
        ensure!(
            end["clock_id"] == response["clock_id"] && o["clock_id"] == end["clock_id"],
            "mixed clock domains"
        );
        let order: Order = serde_json::from_value(o["order"].clone())?;
        // Paper's submission boundary is prepared intent, before durable write and send.
        let at = ns(o, "submitted_ns")? + 250_000_000;
        let mut book = Book::default();
        let mut connected = false;
        for r in frames.iter().take_while(|r| r.input.process_ns < at) {
            match &r.input.event {
                InputKind::Open => {
                    connected = true;
                    book = Book::default();
                }
                InputKind::Close { .. } | InputKind::Stop { .. } => {
                    connected = false;
                    book = Book::default();
                }
                InputKind::Frame { text } if connected => {
                    if let Some(up) = book::parse(text, &m.universe, r.input.receipt_ns, r.input.process_ns)?
                    {
                        if up.market == order.edge.market {
                            book.apply(&up);
                        }
                    }
                }
                _ => {}
            }
        }
        ensure!(connected, "observer disconnected at arrival");
        // Each real order is already in the tape. Evaluate the single recorded intent against its own book.
        let f = execute_model(&order, &book, &m.universe, &m.config, at, None, 9)?;
        let mut qty = Decimal::ZERO;
        let mut value = Decimal::ZERO;
        let trades = o["trades"].as_array().context("trades")?;
        for t in trades {
            let q = dec(t["qty"].as_str().context("quantity")?)?;
            qty += q;
            value += q * dec(t["px"].as_str().context("price")?)?;
        }
        let modeled = profile.confirmation_delay_ms(orders.len() as u64);
        let actual = rounded_ms(ns(end, "at_ns")? - ns(o, "submitted_ns")?);
        new_error += modeled.abs_diff(actual);
        old_error += 500u64.abs_diff(actual);
        let send_wall =
            ns(response, "receipt_utc_ns")? - (ns(response, "at_ns")? - ns(&response["data"], "sent_ns")?);
        let apparent = trades
            .iter()
            .filter_map(|v| v["exchange_ms"].as_u64())
            .min()
            .map(|v| i128::from(v) - i128::from(send_wall / 1_000_000));
        orders.push(json!({"market":m.universe.markets[order.edge.market].coin,"purpose":o["purpose"],"qty":qty,"paper_qty":f.qty,
            "real_vwap":value.checked_div(qty),"paper_vwap":(if order.edge.buy { f.spent } else { f.gross }).checked_div(f.qty),
            "terminal_ms":actual,"profile_ms":modeled,"exchange_first_fill_minus_local_send_ms":apparent}));
    }
    ensure!(orders.len() == 8 && new_error < old_error, "held-out confirmation timing did not improve");
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"training":classes,"pre_entry_ms":checks,"holdout":orders,
        "old_mean_abs_error_ms":old_error as f64/8.,"new_mean_abs_error_ms":new_error as f64/8.}))?
    );
    Ok(())
}
