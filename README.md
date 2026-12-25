# Bellman-Ford Arbitrage Screener (Hyperliquid spot)

This is an **arbitrage opportunity screener and paper trader** for Hyperliquid spot markets, built on the **Bellman–Ford** view of currency arbitrage: tokens are graph nodes, every market is a pair of directed edges weighted by `−ln(rate × (1 − fee))`, and a round trip that ends with more than it started with is a **negative-weight cycle**. It watches the public WebSocket feed, finds fee-positive conversion cycles of 3–6 trades (e.g. `USDC → HYPE → USDT0 → USDC`), and simulates execution using observed books, assumed latency, lot sizes and modeled fees.

**Paper by default.** Continuous collection needs no credentials and sends no orders. An optional live feature provides explicitly armed, bounded spot execution tests and finite live sessions. Production live trading is disabled; the continuous service remains the paper screener.

> **Paper model 12 (format 13):** one bound, `max_bailout_loss_bps` (default 100), on the two paths that sold held inventory at any price. (1) *Entry:* skipped when selling the holdings after any leg but the last, at the direct T/USDC top bid net of the fee, would lose more than the bound; no fresh bid, or under one lot, counts as a total loss. `reserved` records the figure as `bailout_loss_bps`. (2) *Later legs:* a leg re-priced further than the bound from its planned limit is not sent (`order_rejected`, reason `planned_price_moved`); cleanup sells the holding direct. Limits: the entry bound is checked once, at decision time, on the top bid only; cleanup itself is unchanged; thin-market routes are skipped whether they would have won or lost. Same epoch and accounts, but fix-forward: the model-11 build cannot resume a format-13 run. Older formats replay unchanged; `replay --local-timing --execution-model 12` gives the counterfactual and also prints `reserved` and `order_rejected`. Incidents and evidence: [validation](DOCS/VALIDATION.md#paper-model-12-bounded-bail-out--4-december-2026).
>
> **Paper model 11 (format 12):** a book relayed by the hub is aged from the hub's receipt, not bellman's. The hub resends its cached book on every subscribe, so after a reconnect a book up to 18.6 minutes old (seen 2026-11-26) counted as just received for one quote age. Across the model-10 epoch through 2026-11-29, 13 of ~23 M frames waited over 1 s in the hub, all in two reconnect bursts, and no entry came within 37 h of one. Same host clock; normal relay adds under 1 ms. A book older than every age limit is dropped. The hot screen still counts such a book; entries and fills do not. The upgrade continues the current epoch and accounts, but is fix-forward: the model-10 build cannot resume a format-12 run. Model 10 is otherwise unchanged and older formats replay unchanged.

> **Paper model 10 (format 11), both timing profiles:** no unknowable fill can pause an account any more. Before, three paths paused one permanently, and only a new epoch cleared the pause: a fill with no arrival evidence, any stop or restart with an order in flight, and a restart after an earlier unobservable fill. Every epoch except model 8's froze this way; on 2026-11-23 model 9 froze its 500 ms account on a third leg (book 910 ms old) and its 250 ms account on a cleanup sell (783 ms). (1) A later leg or a cleanup sell is held, inventory kept, until its book will still be fresh on arrival. The refreshing frame submits it. Past the age limit itself, the existing reject/cleanup path ends the hold. (2) If evidence is still missing at arrival (reconnect, invalid frame), the IOC is booked as cancelled: no fill, the attempt cleans up, and it is excluded from performance (`assumed_cancellations`). (3) A stop or restart settles the in-flight order the same way, keeping an observed fill, and the route goes to cleanup. Compose adds an observational healthcheck: the container is unhealthy if the minute summary stalls, an account pauses, or an attempt stays open more than 30 minutes. Older formats replay unchanged; `replay --local-timing --execution-model 10` gives the counterfactual. Counterfactual replays print each `attempt_ended`, `assumed_cancelled` and `execution_unresolved` event to stderr. See [validation](DOCS/VALIDATION.md#paper-model-10-no-permanent-pauses--25-november-2026).
>
> **Paper model 8 (format 9):** as model 7, plus one entry rule. An account skips an entry when its first-leg book will already be past the freshness limit (`min(quote_age_ms, depth_age_ms)`) on arrival, one latency later. Without a newer frame that fill is unknowable and pauses the account for good: on 2026-11-08 a quiet USDT0 book, 830 ms old at decision, froze the 250 and 500 ms accounts of epoch `model7-2026-11-07` on their first trade. Over that epoch's 303 entries, about 1% at 250 ms and 7% at 500 ms would have been skipped (an upper bound). A live trader can apply the same rule. Later legs are not gated and can still go unresolved. Older formats replay unchanged; `replay --execution-model 8` gives the counterfactual.
>
> **Paper model 7 (format 8):** as model 6, with three sizing fixes from a 2026-11-07 review. Plans size each leg on the depth the account's shadow still has, the same depth repricing uses at submission; before, a plan could clear 5 bps and then fail its own repricing (`planned_funding_shortfall`) on an unchanged book. A buy whose budget reaches a sliver of a far level keeps the largest whole-lot quantity affordable at its own limit, instead of taking the far limit for everything. A trim never rejects a route for falling below the 10-USDC minimum; it stops at the smallest legal lot. Older formats replay unchanged.
>
> **Paper model 6 (format 7, epoch `model6-2026-11-07`):** as model 5, except an IOC whose unseen deeper remainder might have filled no longer pauses the account forever: only the visible fill is booked, the remainder is assumed cancelled, the leftover goes through normal cleanup, and the attempt is excluded from performance (counted as `assumed_remainders`). Under model 5 this froze all three accounts within a day of every epoch. Older formats replay unchanged.
>
> **Paper model 5:** pooled lot-aware sizing and automatic confirmed-inventory cleanup. Existing balances and the funding epoch continue across the upgrade. Optional live accounting stays at version 2. See [validation](DOCS/VALIDATION.md) and the dated [observation review](DOCS/OBSERVATION_REVIEW.md). Profitable live arbitrage has not been demonstrated.

### Local execution timing (model 9)

`run --local-timing` uses the September 30 local spot order journals. The 100/250/500 ms scenarios specify **arrival only**. The primary assumes 250 ms. Each reservation follows a delayed account check and a fresh valuation of the selected route and size. Simulated proceeds become available at a separately sampled terminal-confirmation deadline. The profile uses six ordinary forward IOC observations, including one confirmed before a controlled shutdown. Two intervals from the preceding cycle's completion to the next entry estimate approximate the account check. Cleanup uses the forward timing sample because the training session contains only one recovery sale. Public book age is measured from local receipt.

Run `docker compose run --rm -T check cargo run --release --locked --example local_calibration` to reproduce the training and eight-order held-out comparison from the saved journals. For a fixed recorded prefix, run `replay RUN --verify`, then `replay RUN --local-timing --surviving-depth-pct 75` via the screener image. Repeat with 100 and 50. The percentage reduces visible size at simulated arrival, after accounting for previously consumed lots. Each comparison starts with independent funds. `accounts[].local` reports timing draws, entry checks, cleanup orders and adjusted closed profit by route. `arrival_book_age` reports price and quantity ages for each arrival assumption. Switching the continuous profile requires a clean predecessor and a new paper epoch.

For an existing model-8 installation, stop the paper screener cleanly, build the new image, and initialize the new epoch once with `docker compose run --rm --no-deps screener run --local-timing --new-paper-epoch YOUR_NEW_ID --duration 0`. Then use `docker compose up -d screener`. Ordinary restarts restore that epoch.

## How it works

### The math

A market with best bid `b` and best ask `a` gives two edges: selling the base token converts at `b`, buying it converts at `1/a`. Each trade also pays a fractional taker fee `f`. With edge weight `w = −ln(rate) − ln(1 − f)`, a cycle's product of rates exceeds 1 exactly when `Σ w < 0`. Bellman–Ford finds such a negative cycle in O(V·E).

### Bellman–Ford vs. the live detector

Bellman–Ford is a **reference cross-check, not the live detector.** It returns one witness cycle rather than every cycle, and it ignores order-book depth, lot sizes, minimum notionals and latency, which decide whether an opportunity is real. So the live path does this instead:

1. **Discover** all spot markets and enumerate every simple directed cycle of 3–6 trades once (`src/market.rs`). Rotations are deduplicated; direction and market identity are kept. The saved metadata gives **210 routes across 29 markets**: 28 triangles, 90 four-leg, 44 five-leg and 48 six-leg cycles. That is topology, not 210 profitable opportunities. Enumeration ceilings fail loudly rather than publish a partial inventory.
2. On every book update, **re-evaluate every affected route** (including overlapping routes) as a sum of per-edge log terms with cached fee logs. No route is skipped to save time.
3. A positive fee-net route gets a full **Decimal** evaluation against real depth, rounding and fees at each candidate size, then a paper attempt if it clears the entry threshold.

The from-scratch Bellman–Ford (`market::negative_cycle`) is kept for offline cross-checks and is exercised by the test suite.

### Hot and cold paths

1. **Receiver:** stamps UTC and monotonic receipt times *before* parsing, then handles subscriptions, pings, watchdogs and reconnects.
2. **Cold normalizer:** parses and validates books into primitive log prices with preallocated output buffers.
3. **Hot worker:** owns dense quote arrays, fixed-size cycle edges, fee logs and market-to-route indices. The numeric kernel has no allocations, locks, JSON, Decimal math, logging or busy loops (`tests/hot_alloc.rs` counts allocations over 200,000 updates).
4. **Cold evaluator:** depth, quantities, rankings, route episodes and paper accounts.
5. **Background recorder:** append-only records. Overflow or a write failure ends the segment explicitly.

Measured latencies and CPU use are in [`DOCS/VALIDATION.md`](DOCS/VALIDATION.md); the allocation claim covers the numeric kernel only, not the full feed pipeline.

## Run

Everything runs through Docker Compose from this directory:

```powershell
docker compose build screener
docker compose run --rm screener discover               # list markets, fees, routes
docker compose --profile tools run --rm check           # release test suite
docker compose up -d screener                           # continuous paper run
..\cpu_limits.bat apply --live --only bellman-hyperliquid-screener --no-stats
docker compose logs --tail 5 screener
docker compose stop screener                            # stop this service only
```

The service is `bellman-hyperliquid-screener`: persistent `runs/` volume, `unless-stopped`, 1 CPU and 512 MiB. The CPU limit belongs to the central `cpu_limits.bat`; do not hand-edit it.

Bounded test and replay:

```powershell
# 10-minute public test with a controlled reconnect (seconds count after discovery/recovery)
docker compose run --rm screener run --runs runs/smoke --duration 600 --reconnect-after 300
# Replay a recording (replace run-... with a directory in runs/). Start the read-only archive
# first and point the replay at it; one replay at a time.
docker compose --profile tools up -d archive
$a = "HL_ARCHIVE_HTTP=http://bellman-archive-ro:8766"
docker compose run --rm -e $a screener replay runs/run-... --verify
docker compose run --rm -e $a screener replay runs/run-... --latency-ms 100,250,500 --quote-age-ms 500 --depth-age-ms 500
# Counterfactual comparison on fresh accounts; cannot be combined with --verify
docker compose run --rm -e $a screener replay runs/run-... --execution-model 5
docker compose --profile tools rm -sf archive
```

**Do not replay through the live hub** (the Compose default `HL_ARCHIVE_HTTP`): it corrupted its spool during a replay on 2026-12-04 and relayed nothing for 95 minutes. Frames of the last few minutes are only in the hub's spool, so wait about 3 minutes after a run ends. See [validation](DOCS/VALIDATION.md#paper-model-12-bounded-bail-out--4-december-2026).

`--verify` re-checks every recorded engine event under the original assumptions. Latency, freshness, execution-model or forced-entry overrides use fresh, independent accounts and cannot be combined with `--verify`. Observer-only live tapes permit exact replay only; replay never modifies the evidence.

The default paper service now reads Hyperliquid books through the shared
`../HYPERLIQUID_DATA` hub. New format-6 journals store central event references
and the bot's own receipt clocks, decisions and account state. Replay/recovery
resolves exact frames through `HL_ARCHIVE_HTTP` (set by Compose); missing or
expired data fails explicitly. The central archive retains 90 days: preserve
referenced partitions before expiry if a run must remain replayable longer.
Old full-frame journals remain supported. Paper accounting remains model 5;
changing the journal format does not restart the account epoch.

To exercise execution on negative-edge data, force a route (take a real ID from `discover`; the one below is illustrative):

```powershell
docker compose run --rm screener replay runs/run-... --force-route '1B>2S>3S' --force-amount-usdc 100 --force-after-ns 0
```

Forced replay uses separate accounts, one attempt per scenario, normal entries off and profit filters bypassed. Its report is a diagnostic and **not** an arbitrage-performance claim. These `--force-*` flags are replay-only; explicitly armed real validation uses the separate `live validate` command below.

## Configuration (`config.toml`)

| Parameter | Default |
|---|---|
| Cycle length | 3–6 trades |
| Candidate input | 25, 100, 250, 1,000 USDC |
| Paper funding | 10,000 virtual USDC per independent account |
| Paper arrival scenarios | 100, **250**, 500 ms per order. Compose uses local confirmation timing |
| Entry threshold | strictly > 5 bps after size, fee and rounding |
| Adverse IOC limit / unwind | 2 bps / 50 bps |
| Depth feed | `l2_fast = true` (five levels per side) |
| Quote and depth max age | 1 s, independently |
| Socket watchdog | 30 s |
| Recording rotation / cap | 1 h or 256 MiB / 50 GiB on disk (stop, never delete); closed segments zstd-3 (≈ 8–10x) |
| Paper dust | Confirmed quantity below its token's order step; marks are not spendable cash |

Decimal quantities and bps are strings. Set `l2_fast = false` for the slower twenty-level feed; see the [feed comparison](DOCS/DEPTH_FEED_CHECK.md).

## Paper-trading model

- **Order flow.** Each order fixes quantity and limit at submission and fills against the levels available at arrival, after the assumed outbound delay. Only confirmed net proceeds fund the next leg. At the primary 250-ms-each-way setting, a triangle needs at least 1.5 s of assumed network delay plus measured processing delay. One timer per earliest deadline drives execution; observations processed after a deadline cannot improve that fill.
- **Books.** Actual bids/asks and all received levels, with separate BBO/L2 clocks. A fresh traded-side quote outside the fixed IOC limit supports a zero fill. Fresh BBO can support an entire order at the best price; otherwise execution requires coherent traded-side L2. Changed BBO prices/quantities are never stitched into old deeper levels. Unknown deeper remainders are **unobservable** (models 4–5; model 6 books only the visible part, see above), while a partial fill is observable when the fixed limit excludes all unseen worse prices. Opposite-side updates alone do not invalidate an order. A fresh BBO does not refresh L2; stale data, crosses and disconnects invalidate evidence.
- **Sizing and fees.** Each account pools confirmed residuals, sizes downstream lots and trims intermediate buys backward. Estimates use a private copy of its shadow liquidity. Ranking and the strict five-basis-point threshold use cash profit after deducting the decision-time bid value of consumed opening inventory. A later funding shortfall triggers cleanup. Fractional fees are 7 bps base spot taker, with the documented 80% reduction for quote-token pairs inferred from token identities; unverified discounts remain unapplied. `discover` shows provenance. Received-token fees round up to an atomic unit; saved real fills show small rounding differences, so this is a conservative convention. Forward legs retain the 10-quote-token minimum.
- **Shadow liquidity.** Each latency scenario keeps its own finite depth shared across routes. Fills consume it; an identical snapshot does not refill it, and levels beyond a truncated snapshot cannot manufacture replenishment. It persists across restarts. The scenarios are alternatives: **never sum their profit**.
- **Cleanup and continuation.** Failed legs and whole-lot leftovers enter cleanup. Confirmed inventory sells directly to USDC, using the observed `FrontendMarket` sub-$10 exception, at most 50 bps tolerance and the same arrival/confirmation delays. Limited visible liquidity permits a deliberate smaller chunk; a top-only chunk fixes its limit at the observed bid. At most two submissions per token and liquidity opportunity are allowed; after that the account waits for changed traded-side liquidity or a restored eligible view. Identical frames cannot rearm retries or replenish liquidity. Screening continues while cleanup waits. New entries resume after all holdings are sub-lot, marks are fresh and cash is sufficient. No extra purchases or exchange-wide dust-conversion credits are invented. An unobservable fill retains its reservation and pending order; later quotes cannot reconcile it.

This is a local receipt-time model, not a reconstruction of the matching engine. Public books reveal neither queue priority nor true executable latency.

## Recorded evidence

Each `runs/run-...` directory contains:

- `manifest.json`: raw metadata, market/token identities, fees, configuration, source hashes, CPU quota and restored account state.
- `events-*.jsonl`: ordered raw frames with clocks, decisions, orders, fills, episode boundaries and balances. When a segment closes it is compressed losslessly to `events-NNNNN.jsonl.zst` (round trip verified byte for byte before the original is removed); the newest segment of every run stays plain, so live writing and terminal-checkpoint recovery never read compressed data. Replay, recovery and `depth-probe` read both forms. Older runs are migrated once, with the screener stopped: `docker compose run --rm screener compact` (optionally `compact runs/run-...`).
- `status.json`: minute summary, rankings, accounts, inventory marks, and separate structural / dormant / fresh-price / executable-depth coverage.
- `final.json`: shutdown result. A clean run needs `recording_complete = true` and a checkpoint matching the durable terminal record; the file's existence alone proves nothing.

New recordings use manifest **format 5**, preserving source clocks and `bbo:top`, `bbo:zero` or full-L2 execution evidence. Formats 1–4 still verify with their original behavior. Full-L2 coverage excludes BBO-only quantity; successful size estimates identify their execution sources. `--execution-model 3|4|5` uses fresh comparison accounts and labels the result counterfactual. Account-specific eligibility and estimates are journaled separately from the inventory-free route screen.

**Reading the numbers.** `realized_usdc` retains its historical cash-change meaning. Model 5 separately reports cash change, inherited-inventory recovery proceeds, adjusted closed-cycle profit and counter deltas from the model transition. Selling model-4 holdings cannot become model-5 arbitrage profit. Residual quantities, actual lots, marks and ages remain separate; pending reservations and unresolved exposure are not profit. Episodes end on observed failure and are censored by missing data. Exchange timestamps keep millisecond resolution; receipt clocks use nanosecond storage resolution, **not** nanosecond accuracy. Replay preserves local order and measured processing delay. The 100/250/500-ms grid is a sensitivity assumption for the intended Tokyo deployment, whose execution timing is unverified.

## Operations

- **Recovery** follows the durable `runs/current.json` pointer. A validated format-3–5 terminal checkpoint restores all accounts; unclean or legacy segments use verified prefix replay. Upgrading to model 5 requires a clean predecessor checkpoint and journals the transition without new funding. Only confirmed inventory pauses become cleanup waiting states; unknown orders remain unresolved. Waiting cleanup and retry/depletion state persist. A recording gap during an order blocks that attempt. Metadata and fees refresh on restart in a new segment.
- **Independent paper epochs.** After a clean shutdown, `run --new-paper-epoch ID` explicitly starts separate 10,000-USDC accounts and shadow ledgers. The manifest and terminal checkpoint identify the epoch and predecessor run; old accounts and unresolved exposure remain in their original evidence. Reusing the current ID restores balances without adding funds; older IDs are rejected. Ordinary restarts continue the current epoch. Never pool account outcomes across epochs or latency scenarios.
- **Self-recovery.** A continuous run that fails restarts itself in the same epoch after 1, 2, 4 … 30 minutes; the backoff resets after an hour of running. Failures include channel overflow, writer or disk errors, task panics, discovery or recovery errors. While waiting, `runs/blocked.json` shows `"state": "retrying"` and the reason. Only the recording cap is a deliberate stop: `runs/RECORDING_LIMIT_REACHED` blocks startup until an operator resolves storage, and nothing is deleted. Bounded runs exit non-zero instead.
- **Unclean stops.** Every run writes `status.json` on its first loop iteration and every minute. After an order or fill event it is rewritten within 1 s (at most once a second). After an unclean stop (no clean `final.json`), paper accounts resume from it: at most ~1 s of account activity and ~60 s of market-only state (shadow depletion) are rolled back. In-flight orders are settled (model 10).
- **Watchdog.** If the main loop, which ticks every 50 ms even with no market data, makes no progress for 5 minutes, the process exits and Docker restarts it. Startup and shutdown are not covered.
- **Hub silence.** 30 s without an `l2Book` or `bbo` frame reconnects; hub pongs, acknowledgements and status frames do not count. A hub whose upstream is dead shows as climbing `connections` in the minute log; the healthcheck does not flag it.
- **Delistings.** At restart, a held token that vanished, changed precision, or has no subscribed T/USDC market (the one cleanup sells on) is written off (`model5.written_off`), and any attempt using it ends. An observed fill is settled first, and the ended attempt's cash change is booked in `cash_change`. Its sellable holdings go through normal cleanup. Before, such a token blocked every restart or every future entry. A delisting mid-run idles the affected account until the next restart.
- **Verification.** `replay --verify` prints how far it verified. A clean recording must reach its terminal checkpoint, so lost trailing segments fail instead of passing as a shorter run.
- **Transient outages** (connection failures, timeouts, 5xx, rate limiting) on the metadata fetch retry with capped backoff, including when Docker starts before networking.
- **Dust recheck.** Model 5 automatically rechecks marks and confirmed cleanup on feed/health events. The old dollar dust allowance and explicit reconciliation behavior remain part of historical replay only. Unknown fills never resume automatically.

For a future AWS `ap-northeast-1` host, copy a public run manifest and run this bounded calibration there (the output directory must be new):

```powershell
docker compose run --rm --entrypoint depth-probe -e AWS_REGION=ap-northeast-1 screener runs/run-... runs/tokyo-calibration 600 --tokyo-calibration
```

It uses fast public depth only and records ping RTT, cadence, receipt-to-parse delay, reconnects and the effective CPU quota. It does not measure the engine queue or order confirmation. Hyperliquid returns transaction responses after committed L1 execution ([API servers](https://hyperliquid.gitbook.io/hyperliquid-docs/hypercore/api-servers)); public ping RTT cannot establish those timings. Calibration never changes the latency grid. No VPS is provisioned by this command.

Review coverage after 24 hours, and accumulate at least seven **healthy** recording days across activity conditions before drawing conclusions.

## Tokyo VPS

`vps.py` deploys the paper bot to a Linux server as a systemd unit and brings its recordings home (`deploy`, `status`, `logs`, `pull`, `live ...`; see its header). The binary is taken from the image built and tested here; nothing compiles on the server. Without `HL_PUBLIC_WS` the bot connects to Hyperliquid directly and records raw frames, so those runs replay with no archive.

**Running since 2026-12-05 05:54 UTC** on XEMM's Tokyo server as `bellman-paper`: the validated model-12 build (`python vps.py deploy bellman-hyperliquid:model12`), no credentials. Since 10:41 UTC its accounts use timing measured on that server, under epoch `tokyo-measured-2026-12`: arrival 650 / 700 / 750 ms, confirmation and account-check delays sampled from real orders (`vps.py`, `TOKYO_*`). Hyperliquid matches an order about 0.5 s after it is sent, so the built-in 100 / 250 / 500 ms grid was optimistic; the accounts on this PC still use it. The PC service keeps running; the two are separate experiments with separate accounts.

- **Shared address.** Hyperliquid allows one IP 10 WebSocket connections. XEMM's units hold 7 and this bot 1, so 8 of 10; the user accepted that for the paper bot only. A real-order session would make 9: every `vps.py live` action still refuses that host and needs `BELLMAN_HOST=user@ip` (another server or address) in `freqtrade/VPS/vps.env`.
- **If XEMM's Hyperliquid reconnects fail while Hyperliquid itself is up** (a rate-limit rejection, or the live bot's Hyperliquid book missing for seconds with no 5xx or timeout lines around it; the dry runs read Hyperliquid from their own simulated venue on loopback, so their gaps do not count): `systemctl disable --now bellman-paper`. An exchange outage looks different: 502s everywhere, and this PC's hub loses its feeds at the same second (2026-12-05 08:39 UTC, two minutes; the bot was not the cause).
- **Disk.** Recordings on the server are capped at 3 GiB and the unit restarts itself every day (the cap is a running total that only a restart recomputes). If the pull does not run for about 3 days the bot blocks itself at the cap, and the next pull clears the block and restarts it. The scheduled task "Bellman Tokyo pull" runs `python vps.py pull` daily: closed files are copied to `runs-tokyo/`, checked by SHA-256, and finished runs are then deleted from the server. `runs-tokyo/` is kept under 30 GB, oldest first.
- **Daily look:** `python vps.py status`, or `python check.py` in `freqtrade/VPS`.

See [validation](DOCS/VALIDATION.md#real-order-guards-and-the-tokyo-vps--5-december-2026).

## Layout

| Path | Contents |
|---|---|
| `src/market.rs` | token/market universe, cycle enumeration, Bellman–Ford cross-check |
| `src/hot.rs` | allocation-free numeric detector and the normalizer/worker pipeline |
| `src/book.rs`, `src/hyperliquid.rs` | BBO/L2 parsing and validation; WebSocket transport and clocks |
| `src/engine.rs`, `src/paper.rs`, `src/quantity.rs` | cold evaluator, paper accounts, Decimal IOC accounting |
| `src/journal.rs` | recording, checkpoints, recovery and replay |
| `src/config.rs`, `config.toml` | configuration |
| `tests/` | research checks and the zero-allocation hot benchmark |
| `DOCS/` | [`PRD.md`](DOCS/PRD.md) (current spec), [`VALIDATION.md`](DOCS/VALIDATION.md) (dated measurements), historical plans and supplied research references |
| `review/` | frozen review evidence and version-specific diagnostics, including the archived Binance prototype; these are not current runtime instructions |

The executable keeps its historical name, `bellman-arb`.

## References

[Spot metadata](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint/spot) · [WebSocket subscriptions](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/websocket/subscriptions) · [Fees](https://hyperliquid.gitbook.io/hyperliquid-docs/trading/fees) · [Tick and lot size](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/tick-and-lot-size) · [Order constraints](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/error-responses)

## Bounded real spot execution

The default build excludes signing. Build the optional feature explicitly for one-off tests:

```powershell
docker build --build-arg FEATURES=live -t bellman-hyperliquid:live .   # never the paper service's :local tag
$live = 'run','--rm','--init','--stop-timeout','150','--cpus','1','--memory','512m','-v',"$PWD/runs/live:/app/runs/live",'-v',"$PWD/../HYPERLIQUID_KEYS/bellman_ford.env:/run/secrets/hyperliquid.env:ro",'bellman-hyperliquid:live','live'
docker @live check
docker @live validate --session spot-live-ID --allow-real-orders
docker @live run --session auto-ID --allow-real-orders --routes '107B>207S>166S,107S>150B>255B' --amount-usdc 50 --loss-usdc 3 --duration 75 --rehearsal-bps -60
```

`--rehearsal-bps` makes `live run` enter loops from that estimate up, losing ones included, so the automatic path can be tested without waiting days for a real opportunity. Without it the configured `min_profit_bps` applies.

**Use a dedicated subaccount and its own API wallet (`../HYPERLIQUID_KEYS/bellman_ford.env`, since 2026-12-25).** Until 2026-12-05 this project's key file was XEMM's, and XEMM's live bot trades with that key on the Tokyo VPS. Hyperliquid numbers orders per key, so a session sharing it would collide with real orders; the old "XEMM inactive" proof only looked at Docker on this PC and was removed. The old file is kept as `hyperliquid.shared-with-xemm.env` and must not be used for orders. `vps.py live creds` refuses a file holding XEMM's wallet or key.

**Model-12 guards on real orders (2026-12-05).** A real entry is skipped when its bail-out figure (`bailout_loss_bps` on `entry_plan`) exceeds `max_bailout_loss_bps`, in every mode (`entry_skipped`, reason `bailout_loss_bound`). Sub-lot remainders are valued at the bid there, as live accounting marks them; counted as lost, one HYPE lot (~170 bps of 50 USDC) would block every small entry. A later leg re-priced further than the bound from its plan is not sent (`order_rejected`, reason `planned_price_moved`) and the attempt unwinds; before, only buys were held to the plan. Cleanup now waits out a feed reconnect inside its 120-second deadline instead of ending the session with inventory held. Tested with real orders on 2026-12-25 ([results](DOCS/VALIDATION.md)).

**What ends a session, and what does not (2026-12-25).** Reads are repeated up to three times; orders never are. A feed reconnect, a briefly missing mark, a trailing read server or a price that goes stale during the durable write no longer ends a session: the bot waits, or sells what it holds and continues. SIGTERM sells the inventory and leaves the session unblocked. After a crash, run `live cleanup --session ID --allow-real-orders`: it finds out what the last order did and sells the rest.

Use a fresh ID once. Reusing it cannot fund another account or repeat validation. Credentials stay local, ignored and mounted read-only; they are absent from the continuous service. These commands operate on **mainnet real money**, even though the chosen subaccount is used for testing. The sibling connector is reference code only.

Live accounting version 2 pools confirmed strategy leftovers, sizes intermediate buys backward from downstream lots, and includes opening non-USDC inventory in the loss baseline. Live ranking uses the same plan as execution; selling old inventory is not counted as new arbitrage profit. Paper formats 1–4 keep their recorded assumptions. Cleanup sells every remaining whole lot directly to USDC using `FrontendMarket` with the existing 50-bps limit; its sub-$10 exception is restricted to confirmed-inventory sells. Each token gets at most two cleanup submissions, with a durable 120-second deadline and no retry of unknown orders. Only confirmed sub-lot balances may remain, marked separately at fresh bids. Their dollar value depends on the token's lot size, not a fixed dust allowance.

The targeted residual check deliberately retains one extra HYPE lot from the second triangle's closing IOC, then immediately sells it through the cleanup path. It does not repeat the earlier interrupted-first-leg test. A failed cleanup blocks further testing. No extra purchases are made just to dispose of sub-lot dust.

Validation permits 50-USDC opening allocations, a 5-USDC session loss stop, 32 signed actions with cleanup reserves, two attempts per required triangle and a 30-minute entry deadline. Both modes test `USDC → HYPE → USDT0 → USDC` and `USDC → USDE → HYPE → USDC`. Omitting `--residual-check` selects the original comprehensive test: cancellation, zero-fill IOC, lost acknowledgement and a deliberate exit while holding the first leg. Inspect that session with `live reconcile --session ID`, then explicitly invoke `live cleanup --session ID --allow-real-orders` with the same read-only credential mount. Forced tests are execution diagnostics, not profitable-arbitrage evidence; the loss stop cannot guarantee final loss.

Real legs use actual confirmed fills, fee tokens and reconciled spot balances, without simulated latency. Live estimates read `userSpotCrossRate` and the configured market adjustments; fill fees are authoritative. Unknown orders are reconciled by their original IDs and never resent. Version-2 cleanup permits two submissions per token within a durable 120-second deadline; legacy sessions retain their reverse-path recovery. Confirmed sub-lot residuals remain inventory; marks use fresh direct-USDC bids and are never spendable. Unknown marks or remaining whole lots block new trading. A per-signer file lock prevents duplicate owners on one host; it cannot see another host. Foreign orders, fills or unexplained balance changes block new trading.

Evidence is separate in `runs/live/<session>/`: durable intents, responses, actual fills, balance checkpoints and an observer-only public/account tape. Its tape can be verified with ordinary `replay --verify`; it cannot create counterfactual paper accounts. Live recovery never advances an old forward route automatically. Storage failure stops inventory orders; only cancellation of this session's resting orders is attempted without a durable intent, leaving recovery explicitly unresolved.

**Non-stop real orders: `live serve`, run on the Tokyo VPS by the `bellman-live` service** (`python vps.py live start --allow-real-orders`; `live status`, `live logs`, `live stop`). It takes the place of `bellman-paper`, never a ninth Hyperliquid connection. One session per UTC day, all routes, 50 USDC per loop. It halts after losing 5 USDC since the first equity of the UTC day, counted over restarts, and also on foreign orders or fills, an unexplained balance change or too little USDC. A halt sells first, writes `runs/live/halt.json` and stays off until `live resume`. After a crash it finishes the interrupted session before trading again. Do not use its key from the PC while it runs: the owner lock is per host.

`live_plan` values a new sub-lot remainder at the bid. Buying 0.71 HYPE delivers 0.7095 after the fee, so 0.70 is sold and 0.0095 HYPE stays, ~140 bps of 50 USDC. Counted as lost, as paper does, no small loop would qualify.

`live run` is available for a future **explicitly authorized finite session**, requiring `--session`, `--allow-real-orders`, `--routes`, `--amount-usdc`, `--loss-usdc` and `--duration`. It retains the five-bps cash threshold and route ranking, with one real account and one attempt per eligibility episode. Size is bounded to 12–50 USDC, loss stop to at most 5 USDC and duration to at most 1,800 seconds. It is not installed as a service and is not started by Compose. The public screener and its three paper accounts continue independently.
