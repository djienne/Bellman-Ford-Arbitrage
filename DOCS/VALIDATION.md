# Validation and public-feed observations

Chronological evidence, 28–30 September 2026. Each section's counts, quotas, paths and source hashes describe that dated run. The initial public tests were paper-only; the later [bounded live tests](#bounded-mainnet-spot-execution-30-september-2026) and [residual cleanup retest](#residual-sizing-and-immediate-real-cleanup-30-september-2026) used real orders. None establishes profitable live arbitrage. Current operating instructions are in the [README](../README.md).

## Real orders from this PC, with faults — 25 December 2026

Own sub-account and API wallet, 100.46 USDC spot, 50 USDC per loop. The automatic mode ran with `--rehearsal-bps -60`, so the loops are deliberate losers: this tests execution, not profit.

| Test (session) | Result |
|---|---|
| `validate`: post-only and cancel, IOC without a fill, two triangles, one reply thrown away, stop while holding leg 1 (`spot-live-20261225-1`) | Pass; the separate `cleanup` sold the held HYPE once |
| Automatic mode, 75 s (`auto-20261225-1`) | 4 entries: 3 completed, 1 sold after leg 2 because the book had moved |
| SIGKILL with an order in flight (`kill-20261225-1`) | The order had filled; `cleanup` found the fill, sent no second one, sold it |
| Network cut for 8 s with an order in flight (`net-20261225-1`) | Reply lost, fill recovered, inventory sold, two more loops completed in the same session |
| SIGTERM while holding leg 1 (`term-20261225-1`, `-2`) | Sold; the first run stayed blocked (fixed), the second restarted without a cleanup |
| Normal 5 bps threshold, 20 s (`normal-20261225-1`) | No entry |

Audit from the exchange's own fills: 46 fills, 1,840 USDC volume, identical to the bot's ledgers; rebuilt balances equal the real ones exactly; 47 orders, 47 distinct ids, none open. Total cost 1.83 USDC, of which 0.93 fees.

Found on the way and fixed:

- `state.json` was read unbuffered, one byte per system call: 40 s for 200 KB on a Docker Desktop bind mount, before every start and every `cleanup`, so also while holding inventory. Now 5 s for the whole command.
- One failed read, a feed reconnect, a missing mark or a price gone stale before sending ended the session. See the README for what happens now.
- `spotState` can carry the balances from before the fill it arrives with (305 ms after the reply, session `spot-live-20261225-1`). The balance check refused it, as it should; REST is now asked after 150 ms.

From this PC an order takes 0.84 to 1.06 s to be answered and a triangle 2.4 to 5.4 s from first to last fill.

**Non-stop mode, same day.** All with real orders and `--rehearsal-bps -60`:

| Test | Result |
|---|---|
| `serve` killed with an order in flight, started again (PC, twice) | Once the order had filled, once not (`iocCancelRejected`); both recognised, inventory sold, next session traded |
| 9 loops on 6 routes in a row (PC) | 36 orders settled; 3 were not sent because the book had aged 1.02 to 1.54 s |
| Day reference raised by 10 USDC (PC) | Loss stop, exit 3; a second start refused |
| 4 loops on the Tokyo VPS (`tokyo-1`) | 4 of 4 completed; answer 0.62 to 0.82 s, confirmed 0.83 s median, triangles 1.6 to 2.6 s |

With almost no HYPE dust in the account, `serve` entered nothing for 7 minutes at the -60 bps threshold: a loop's leftover of almost one HYPE lot counted as a 140 bps loss. It is now valued at the bid (`residual_credit` on `entry_plan`), for real orders only.

## First real entries, and flashed quotes — 26 December 2026

First full UTC day of `serve`: 6 entries at the normal 5 bps threshold, 0 completed, all sold back, −0.21 USDC. The daily change of session at 00:00 UTC worked.

- Five entries (06:30 to 06:42 UTC, estimates 580 to 2,670 bps) followed a LINK0/USDT0 ask of about 220 USDC at 6.1 to 7.3 against a USDC bid of 7.74. The tape shows each such ask bought 0.2 to 0.4 s later, always whole: probably one trader on both sides. The second leg was refused each time (`planned_price_moved`), rightly: the next ask was 13.
- One entry (5.3 bps, HYPE and USDE) got 27 bps less on its second leg.

An entry now needs an opportunity that has lasted 0.5 s (`MUST_LAST`, real orders only). In two days of paper recordings on the PC all 35 LINK0 episodes were shorter (longest 0.46 s), and so were 106 of the 230 others.

## Real-order guards and the Tokyo VPS — 5 December 2026

Goal: run the bot on the Tokyo VPS as XEMM does, paper first, and prepare real orders. Result: the real-order code is prepared and tested without an order. The paper bot runs on the VPS since 05:54 UTC, on XEMM's address, after the user accepted 8 of Hyperliquid's 10 connections for the paper bot only; a real-order session there is still refused.

**Gates before touching the VPS.**

| Gate | Result |
|---|---|
| Binary fits the server | Pass. The `bellman-arb` binary inside the validated image needs glibc ≤ 2.34 (`objdump -T`); the VPS has 2.35. Nothing has to compile there. |
| Hyperliquid's per-IP budget (10 WebSocket connections, 1000 subscriptions, 30 new connections a minute) | **Fail against my rule; relaxed by the user for paper.** XEMM's seven units hold 7 connections (live 1, three Hyperliquid dry runs 1 each, recorder 2, screener 1; counted from every `connect_async` in its two crates) and about 150 subscriptions, at most 613. The rule set beforehand was 6 or fewer, leaving room for XEMM's own reconnects: its loops send no close frame when a link dies, so a dropped socket may still count while its replacement connects. This bot needs 1 for paper and 1 more for a live session. |
| A separate address on the same server | Not available for free: `api.hyperliquid.xyz` has no IPv6 address (`getent ahostsv6` returns only mapped IPv4; `curl -6` fails), though the server has IPv6. |

I stopped there and gave the user three options: another server, a second IPv4 address, or accepting the shared address for the paper bot. They chose the third ("run it as dry run from the vps"). `vps.py deploy` no longer refuses a host with `xemm-*` units; every `vps.py live` action still does (checked after the change: `live check` exits before connecting), because a real-order session would be a ninth connection.

**Paper deploy, first hour (05:54:30 to 06:55:04 UTC).** Image `bellman-hyperliquid:model12` (`a70d2c678f4b`), unit `bellman-paper`, epoch `tokyo-2026-12`, run `run-1796450070350704323`. The unit has a start limit (5 starts in 10 minutes) so a crash loop cannot keep opening connections.

| Measured | Before the deploy | First hour |
|---|---|---|
| Bot's established connections to port 443 (`ss`, 13 polls) | none | 1 at every poll |
| Books accepted / invalid | | 294,630 (81 a second; the PC run averages 86) / 0 |
| Bot memory, CPU | | 8 to 13 MB of the 256 MB allowed; 37 s of CPU in 61 minutes |
| Server load, memory available | 0.26, 532 MB | 0.10 to 0.44, 510 to 556 MB |
| XEMM units active, restarts | 7, 0 | 7, 0 |
| XEMM Hyperliquid warning lines | 24 h: 46 "server closed the stream" and 19 "reset by peer", every one recovered before the 5 s repeat, no rate-limit rejection; 8 in the 65 minutes before | 0 |
| Recording | | 192 MB raw, 20.1 MB once compressed: 0.48 GB a day |
| Positive episodes, entries | | 8, none (quiet market: the PC accounts made one entry each between about 01:15 and 06:53) |

- **Disk.** The unit was deployed to restart every 3 days. That would have hit the 3 GiB cap: the running total starts from everything under `runs/`, so a run carries the run before it (about 1.45 GB compressed plus up to 0.19 GB for its last, uncompressed segment), then adds 20.1 MB an hour and about 0.4 GB for two uncompressed hourly segments, reaching 3.22 GB near hour 59 of 72. Found by reading `Journal::open` after the deploy, before it could happen. The unit now restarts daily (`RuntimeMaxSec=1d`, unit file replaced and reloaded without a restart): about 0.67 GB carried plus 0.87 GB of its own, 1.5 GB. Three days without a pull still reach the cap, and the bot then blocks itself until the marker is removed. Free disk went from 9225 MB to 9193 MB.
- **Restart, pull, replay.** `systemctl restart` at 06:55:04 logged `Run saved` and a clean deactivation; `run-1796453704917463921` continued epoch `tokyo-2026-12`. `vps.py pull` copied the finished run's 5 files, matched their SHA-256 and deleted the server's copy. `replay --verify` of that run on this PC: "verified through sequence 367562, the terminal checkpoint", on the deployed build and on the build with the real-order guards, with byte-identical reports. The run holds no trade, so this shows that a Tokyo recording replays and that the new build reproduces a quiet hour; it does not exercise the trade paths.
- **Daily pull.** Scheduled task "Bellman Tokyo pull", 04:30 UTC, ran once by hand with result 0.
- **Rule if it goes wrong.** `systemctl disable --now bellman-paper` on an XEMM unit restart, a rate-limit rejection, or `xemm-live`'s Hyperliquid book missing for 5 s or more while Hyperliquid itself is reachable (no 5xx, stall or timeout lines in the same minutes, and this bot connected). The first version lacked that last condition and stopped the bot for an exchange outage; see below. A monitor on this PC applies the rule while its session lives; otherwise nothing does.

**Hyperliquid outage at 08:39 UTC: the first mass reconnect at 8 connections.** All eight sockets on the address dropped together, which is the case the 8-of-10 worry is about.

| Time (UTC) | Tokyo address | This PC (another address) |
|---|---|---|
| 08:39:36 to 08:39:38 | All seven XEMM Hyperliquid sockets and the bot's reset without a closing handshake | Hub lost both feeds at 08:39:37 and 08:39:38 |
| 08:39:38 to 08:41:10 | `502 Bad Gateway` on every WebSocket connect, 502 and 503 on REST | Hub got `502` at 08:40:03; the bot's books stopped |
| 08:40:55 to 08:41:18 | Connects stall instead (screener, XEMM live, the bot's `deadline has elapsed`) | |
| Books back | XEMM live about 08:41:50 (130 s gap), the bot about 08:41:55; two XEMM dry runs at 08:42:37 and 08:42:47 | Bot about 08:41:36 |

- **Cause.** The exchange. The same failure reached another address at the same second, and every failure line on the Tokyo address is a 5xx, a TLS handshake failure, a connect stall or a timeout; none is a rate-limit rejection. Nobody here has seen what Hyperliquid returns for an eleventh connection, so the absence of `429` alone would prove little; the PC cross-check is the stronger clue.
- **The two late dry runs.** Their relay's `connect_async` has no deadline and its backoff doubles (`dryrun/feed.rs`); it logged nothing between its last 502 at 08:41:03 and the books returning, the seconds in which the programs that do have a deadline logged stalls. No refused or closed connection appears while the bot already had its feed.
- **Before the bot.** XEMM's journal holds Hyperliquid 5xx lines on each of 1 to 4 December (17 to 43 a day) and a 70 s book gap on 3 December.
- **The bot's share.** 7 failed connects in 100 s (its 1, 2, 4 ... 30 s backoff) of about 108 from the address.
- **What the monitor did.** At 08:48:46 it saw the 130 s gap and stopped the bot at 08:48:47 (`Run saved`, clean), six minutes after XEMM's last warning: the stop protected nothing. The bot was restarted at 08:53:08 (`run-1796460788819906952`, same epoch), 4 min 21 s down, and the rule was corrected as above.


**Measured timing for the Tokyo accounts (from 10:41 UTC).** The first Tokyo accounts used the built-in 100 / 250 / 500 ms delays. Measured from real orders, those were optimistic: Hyperliquid matches an order about half a second after it is sent, from Tokyo as from this PC.

| Quantity | Measured | From |
|---|---|---|
| Order sent to matched (the fill's block time) | Tokyo: median 526 ms, p10 473, p90 601 (n = 76, 2026-11-11 to 12-05); 519 over all 229 since 2026-10-27 | Real Hyperliquid perp IOCs of the live XEMM bot on the same server (`executions_CASHCAT-LH.jsonl`) |
| Same, from this PC | 605 to 817 ms, median 685 (n = 15) | This project's spot IOCs of 2026-09-30 (`runs/live/spot-*`); the longer route accounts for the 160 ms |
| Reply after the block | This PC: 320 to 431 ms, median 347 | Same journals |
| Book frame after its block | Tokyo: `bbo` median 175 ms, `l2Book` 199, p90 about 250 (2,845 frames, one minute) | The Tokyo recording, `receipt_utc_ns` against the frame's `time` |
| Sent to fill evidence in hand | Tokyo: median 757 ms, p10 670, p90 1099, four values over 2 s, max 20.1 s (n = 76) | XEMM, which waits for the REST fills listing |
| Account check before an entry (three queries in sequence) | Tokyo: 33 to 41 ms (n = 8, an empty account); this PC 908 and 967 | Timed from the server on one kept-alive connection |

- **Arrival in the engine's frame.** The engine runs on receipt time, so the book it holds at "arrival" must be the one that shows the matching block: 526 ms to match plus about 187 ms for that book to reach the server, 713 ms. The two terms compare the server clock with the exchange clock in opposite directions, so the unknown skew cancels in the sum. Spot (this PC) and perp (Tokyo) agree once the route is taken off, which answers the worry that XEMM's orders are perps.
- **The 187 ms was too low (2026-12-23), profile not changed.** It came from one minute. Over 5 to 23 December, 56 samples 8 hours apart give median delays of 255 ms (`bbo`) and 274 ms (`l2Book`), usually highest around 14:00 UTC (up to 365 / 384). With 526 ms to match, arrival is nearer 790 ms than 713, so the 650 / 700 / 750 accounts are probably optimistic. The server clock was up to about 50 ms off until 13:26 UTC on 2026-12-23, and the skew cancels only between measurements of the same period, so both terms need measuring again on the corrected clock before a new epoch.
- **Profile, no code change.** `vps.py` writes it into the uploaded `config.toml`: arrival accounts 650 / 700 / 750 ms, the 76 measured confirmations (the engine needs each above the slowest arrival, so 35 values under 751 are lifted to 751; the median stays 757), the eight measured account checks, 100% surviving depth, as on this PC. New epoch `tokyo-measured-2026-12`, fresh accounts. Confirmed in the run's manifest and in `status.json`; `quote_age_ms` and `depth_age_ms` stay 1000, the value real orders check at send.
- **The same recording at the measured arrival.** The Tokyo run of 08:53 to 10:22 (89 minutes, the first with trades) ended at +3.07, +0.33 and +1.56 USDC on its 100 / 250 / 500 ms accounts (6/0, 4/2, 5/1 completed/cleaned). Replayed at 650 / 700 / 750 ms (confirmation at twice the arrival, slower than measured): +1.66, +1.66 and +1.55, each 5 completed and 1 cleaned. With the book-age limit at 1500 ms instead of 1000 the entries are the same, so the rule that skips an entry whose book would be stale on arrival did not bite here. Six attempts an account say nothing about profit.
- **The measured-timing path, exercised.** The live accounts had not traded on the new profile when this was written. `replay --local-timing --latency-ms 650,700,750` of the same recording runs the same code path with this PC's slower samples (account check 908 and 967 ms, confirmation 1.3 to 1.8 s): 2 to 4 account checks, one reservation and one completed attempt an account (+0.81, +0.81, +0.40 USDC), no pause. The slow account check is what removes the other entries there; Tokyo's takes about 40 ms.
- **No entry in the first 5 hours on the measured profile, and why.** From 10:46 to 16:24 the three Tokyo accounts reserved nothing (no account check started), while the PC accounts made a dozen 25-USDC entries on the same triangle (HYPE/USDC `@107`, USDE/USDC `@150` at 1.4 bps, HYPE/USDE `@255`).
  - *Not timing.* The closed part of the recording (10:46 to 15:46) replays with zero entries as configured, with both book-age limits at 2 s, and at 100 / 250 / 500 ms (all three with the run's own USDC-only accounts: counterfactual options drop `initial_accounts`, `src/journal.rs:575`).
  - *The plan's accounting.* A plan's profit is cash change minus the leftovers it spends, marked at bid (`src/quantity.rs:497-507`); a sub-lot it creates is not credited. A USDC-only account buying 0.44 HYPE receives 0.4397 after the fee (taken in HYPE) and can sell only 0.43, so at 25 USDC the plan scores about -214 bps (forced replay at model 11; at model 12 the 100 bps bail-out bound also refuses it) although the stranded 0.0097 HYPE is worth about the edge. All 83 PC reservations of the current run opened with such sub-lots; none with USDC alone. The first Tokyo accounts likewise made their first six entries at 1000 USDC before any 100 or 250 USDC entry.
  - *The missed entries were losers.* The PC's 12 attempts in the window all ended `cleaned`, 8 after `planned_funding_shortfall` (leg 2 could no longer fund its planned quantity on arrival), together -0.43 USDC. The same Tokyo recording with only the PC's sub-lots added to the accounts (manifest edited, Tokyo timing) makes 38 / 45 / 37 attempts, 1 completed, -1.39 / -1.63 / -1.52 USDC. So the uncredited sub-lot kept the fresh accounts out of trades that lost; it is a conservative asymmetry, not the cause of lost profit. Why leg 2 fails this often was not examined.
  - Limits: five hours of one quiet afternoon; the -214 bps and the seeded replay were run by a helper agent (`scratchpad/dust-check`), the code lines, the PC outcomes and the seeded totals checked by me.
- **Second stop by the watch, 21:14 UTC, and why it was lifted.** The watch stopped the bot for a 23.6 s Hyperliquid book gap on the CASHCAT-LH dry run at 21:08, with no exchange error or rate-limit line. That book does not come from the exchange: a dry run's `[HYPERLIQUID ...]` stream connects to its own simulated venue on loopback (`src/dryrun/hyperliquid.rs:231-245`, which closes the stream when its feed follower ends), fed by the dry run's upstream connection, which logged one reset at 21:06:51 and reconnected without a refusal. The paper bot's own stream stayed up through the gap, and connection resets hit Lighter and Aster in the same minutes. The per-IP limit cannot act on a loopback hop, so the bot was restarted at 21:19 (accounts carried over: +1.72, +2.10, +2.10 USDC) and the rule now counts gaps on `xemm-live` only. A 73.5 s gap of the same kind (HYPE-HL dry run) occurred on 2026-12-03, before the bot existed.
- **Two more mass reconnects at 8 of 10.** XEMM's syncs at 09:48 and 09:58 each reopened five of its Hyperliquid sockets while the bot held its one: no connect error and no warning on the restarted units. Unlike the 08:39 outage, the exchange was answering normally.
- **Restart keeps the accounts.** At 10:22 a plain restart carried the three balances, their sub-lot tokens and the counters over unchanged; the first restart test had no trade to restore.
- **Regression evidence closed.** `replay --verify` of that traded run: "verified through sequence 525766, the terminal checkpoint" on the deployed build and on the build with the real-order guards, byte-identical reports (15 completed attempts, 3 cleaned). This replaces the nine-event comparison above.
- **Fee.** The config's 7 bps is the account's recorded spot taker rate (`userSpotCrossRate` 0.0007 in the September preflight), no discount.
- **Disk.** `vps.py pull` now also clears a recording-cap block: tested with a hand-made marker, it copied and deleted the finished run, removed the marker and restarted the unit on the same epoch. XEMM's two build trees on the server (0.87 GB) were deleted, since nothing compiles there any more; 9.86 GB free.

**Cost to XEMM on the shared CPU.** Processing went from 0.06 ms a frame (05:54 to 08:48, 5 to 8 positive episodes) to 1.2 ms (from 08:53, 210 episodes in 89 minutes), about 8 to 11% of the server's one CPU instead of 1%. The likely cause is the cold evaluator running on every frame while a route sits in a positive episode; that is a correlation, not a profile, and the 10:46 run showed 1.2 ms with three episodes open. XEMM's own measure did not move: its dry runs' scheduler lateness (p99 per minute) had a median of 1.94 ms (CASHCAT-LH) and 1.79 ms (HYPE-HL) in the two hours before the bot existed, 1.93 and 1.79 with the bot idle, 1.95 and 1.77 with it busy. The unit runs at nice 10 and a fifth of the default CPU weight.

**The key this project held was XEMM's.** `hyperliquid.env` here and XEMM's were identical (same wallet, same private key; compared by hash), and XEMM's live bot trades with it on the VPS. Hyperliquid tracks order nonces per signing key, so a session here would have collided with real orders. The old "XEMM inactive" proof read Docker on this PC only and is removed. Real orders now need a dedicated subaccount and API wallet in `hyperliquid.tokyo.env`; the old file is kept as `hyperliquid.shared-with-xemm.env`, and `vps.py live creds` refuses a file with XEMM's wallet or key (checked: old file refused, a new subaccount with XEMM's key refused, a different wallet and key accepted).

**Changes to real orders** (`src/live.rs`, shared helpers in `src/quantity.rs`):
- **Entry bound.** `quantity::live_plan` records `bailout_loss_bps`; an entry above `max_bailout_loss_bps` is skipped in every mode. Sub-lot remainders are valued at the bid on this path. On the test books, with them counted as lost, as paper does, an ordinary 50 USDC `USDC → HYPE → USDT0 → USDC` plan failed the 100 bps bound (about 190 bps, worked by hand from the printed plan: 0.57 HYPE bought, 0.56 sellable), because the fee is charged in HYPE and leaves the holding just under a lot multiple; every small real entry would be blocked. Valued at the bid the same plan is inside the bound, and a collapsed HYPE/USDC bid scores above 5000 bps.
- **Later legs.** `prepare_planned` re-priced a sell to the current book with no reference to its plan; only buys were capped at the planned limit. Both now go through `quantity::price_moved`, the comparison paper model 12 uses; a rejected leg is journaled (`order_rejected`, `planned_price_moved`) and unwinds.
- **Cleanup during a reconnect.** The cleanup loop failed at once when the account stream was not acknowledged, about 6 s after any reconnect, ending the session with inventory held. It now waits inside its 120 s deadline.

**Checks.**

| Check | Result |
|---|---|
| Release suite, default build | 6 unit, 1 allocation, 71 research pass. |
| Release suite, `--features live` | 27 unit (two new) and 71 research pass. New: `live_plan_rejects_thin_exit`; `prepare_planned_rejects_sell_repriced_past_bound` (a sell 8 bps under plan is sent, one 6% under is not). |
| Paper unchanged: counterfactual replay of the 2026-11-30 tape under model 12, new build against the validated build | All 9 journaled events identical (three `reserved` at 5.698 bps, three `planned_funding_shortfall`, three cleanups at −0.57981122). The new replay was cut at tape hour 7 when the fleet was stopped again and took the archive container with it, so the later `@152` skip was not re-observed; the unit test covers it. |

**Limits.**
- No real order has met the new guards. The first real session is their first execution.
- Three hours on the shared address and one exchange outage show no harm. One mass reconnect is one sample: it began with the exchange answering 502, which may not exercise the per-IP limit the way a network drop on the server would.
- The Tokyo timing is measured, with these gaps: the matching delay comes from perp orders of another bot (this PC's 15 spot orders agree); the book lag from one minute of frames; the confirmation tail from a bot that has no account stream, so it may overstate; and 35 confirmations are lifted to 751 ms. A real spot order from Tokyo would settle each.
- **The accounts on this PC still assume 100 / 250 / 500 ms arrival, while matching alone took 605 to 817 ms from here.** In its receipt-time frame the PC's arrival is about 1 s, so its paper profits are earned under optimistic timing. Left unchanged: a new profile there needs a new epoch and is its own decision.
- Paper entries are 25 to 1000 USDC on 10,000 USDC accounts; the planned real sessions are 25 to 50 USDC. Sub-lot rounding weighs more at that size.
- The paper service on this PC still runs the previous build (`a70d2c678f4b`); its behaviour is the same, its source hash is not.
- The Tokyo timing gain is a hypothesis. From this PC an order took about 1 s to be acknowledged; the VPS measures 14 ms HTTPS to Hyperliquid, but an order reply returns only after the exchange commits it. The planned bounded real test from Tokyo is what measures it.
- The send-time age check and several momentary faults still end a real session as blocked instead of skipping one attempt; `live run` stays bounded to 30 minutes.

## Paper model 12: bounded bail-out — 4 December 2026

**Model 11 deployment (same day).** Model 11 had been built on 29 November but never started. It went live at 16:39:25 UTC: the model-10 run `run-1796367158634080638` stopped cleanly (`recording_complete`), and `run-1796402365521429875` resumed it with format 12, epoch `model10-2026-11-25`, the same balances (10027.72 / 10003.07 / 10012.72 USDC) and no pause. An 851 s hub-resent book arrived on its first connection and was aged out, the case model 11 exists for.

**Why model 12.** Every `reserved` and `attempt_ended` event of the ten runs since 2026-11-07 was read from the journals: 982 attempts, 551 completed, 431 cleaned up. Cleanup normally costs little (median −3.6 bps, 5th percentile −33 bps), and completed attempts land within 11 bps of their estimate (99th percentile 2.6 bps). Ten attempts lost more than 55 bps, −84.99 USDC together, and they fall in two groups.

| Group | Attempts | USDC | What happened |
|---|---|---|---|
| Cleanup dump on a thin market | 3 | −37.89 | `107S>152B>244S>207B` twice on 2026-11-30 (bought `@152` at 1.74, partial fill, cleanup sold at 0.41: −7164 bps each) and `166S>213B>212S` once (bought at 9.90, cleanup sold at 9.12). |
| Later leg re-priced far below plan | 7 | −47.10 | A forward sell, on `@207` in five cases and `@255` in one, was re-priced to the book at submission and filled in full: HYPE 58.69 → 55.10 (twice, 132 s apart, 2026-11-21) and 77.25 → 75.00 (twice, 2026-11-08) while HYPE/USDC had not moved; three smaller ones lost 18–70 bps against the previous leg. The next leg then failed `planned_funding_shortfall`, and the cleanup that followed cost almost nothing. |

In the second group the plan or the submission was usually priced from a `bbo` top a fraction of a millisecond old; why `@207` showed such bids is not established.

**Changes.** One config key, `max_bailout_loss_bps` (default 100), bounds both paths. Format 13; models ≤ 11 are untouched.
- **Entry (`quantity::bailout_loss_bps`, gated in `engine.rs`):** the plan's orders are executed on the decision-time books; after each leg but the last, the holdings are valued at the direct T/USDC top bid net of the fee. The worst shortfall against the stake, in bps, is recorded on `reserved`. Above the bound the entry is skipped. A holding with no fresh bid, or below one lot, counts as worthless.
- **Later legs (`paper.rs`, `continue_model5`):** a re-priced limit further than the bound from the planned limit raises `planned_price_moved`; the existing `order_rejected` → cleanup path then sells the holding direct. A held leg (model 10) is checked each time it is re-priced.
- Counterfactual replays also print `reserved` and `order_rejected`.

**Why 100 bps.** It sits far from both sides of what was measured: ordinary cleanups and ordinary plan-to-fill drift are below 35 bps, and the entries it is meant to stop measured 9423 bps (`@152`) and showed 290–610 bps price gaps (the four large re-priced legs). It was not tuned further; two replayed decisions are a sanity check, not a distribution.

**Checks.**

| Check | Result |
|---|---|
| Release suite | 71 research, 6 unit, 1 allocation test pass (25 unit with `--features live`). New: on a 5 / 10 book model 11 enters and model 12 does not, and a 9.99 / 10 book is entered with `bailout_loss_bps == 10`; when the leg-2 bid falls 6% after entry, model 11 sells into it and loses 5 USDC of 100, model 12 rejects the leg and cleanup loses 0.1; with the bid unchanged, model 12 sends every leg and completes the route for +1. |
| Counterfactual replay of `run-1795965571396657334` (the 2026-11-30 tape), entry bound switched off, first candidate build | Two decisions on the tape: `107S>150B>255B` with a bail-out loss of 5.7 bps, and `107S>152B>244S>207B` with 9423 bps, which then lost 17.91–19.11 USDC per account as it did live. |
| Resume rehearsal, final image, copy of the live pointer, manifest and status, 120 s with the feed flowing | Format 13, model 12, epoch `model10-2026-11-25`, 9911 books, 1 connection, 0 invalid, balances and counts identical, unpaused, clean `final.json`. |
| `replay --verify` of the model-10 run `run-1796367158634080638` (10 segments, clean stop) on the final image | Verified through sequence 3 650 540, the terminal checkpoint: models ≤ 11 are unchanged. Three archive reads returned 503 and succeeded on retry. |
| `replay --verify` of the rehearsal run (format 13) | Verified through sequence 12 392, the terminal checkpoint. |
| Counterfactual replay of the 2026-11-30 tape on the final image, bound on | Same 5 324 457 books. `107S>150B>255B` is reserved with 5.7 bps and ends at −0.5798 USDC as before. `107S>152B>244S>207B` is never reserved. No other entry. Each account ends at 9999.42 USDC, against 9980.31–9981.51 with the bound off. |
| Counterfactual replay of the first 15 h of `run-1794089064854142999` (the 2026-11-08 re-priced legs), bound on and bound off | Not reproduced. The live model-7 accounts entered four times in those 15 h; under model 12 with local timing neither replay enters at all (3 278 821 books, accounts stay at 10 000 USDC), so the guard had nothing to act on. The bound-off run used a manifest overlay as on the 2026-11-30 tape; the report does not echo the value, so that it applied here was not checked. |
| Live, first 3 h of `run-1796417091842369787` (to 23:38 UTC) | 51 entries: 16 completed (+23.33 USDC), 35 cleaned up (−3.07), net +20.26; no pause. `bailout_loss_bps` on `reserved` ranged 3.5–34.6 (median 14.0). Every rejection had an older reason (`planned_funding_shortfall` 18, `quote_unavailable` 5, `insufficient_depth` 4); `planned_price_moved` did not occur. Not explained, on a small sample: 69% of entries ended in cleanup against 44% of the earlier 982, and three cleanups cost over 5 bps more than their decision-time figure (worst −39.9 bps against 6.8). Counterfactual replays of the day's model-10 tape were cut short three times by fleet stops and made no entry under model 11 or 12. |

**Replays no longer go through the live hub.** At 17:03:19 UTC, 12 minutes into the first replay above, the hub overwrote one batch in its spool file, could not archive the file and refused both feeds; the screener received no book from 17:04:00 until the repair and restart at 18:38:53 (95 minutes; accounts idle and unchanged). Two earlier spool incidents (2026-11-21, 2026-11-29) also fall inside long replays, judging by commit times. The fault was reproduced without the hub: an append-mode file on the bind mount loses batches while other threads read it (4 of 5 runs), never without readers and never when the writer tracks its own offset. Fix: `HYPERLIQUID_DATA` `05d9709` with `hub/tests/stress_spool_append.py`, not deployed yet. Until then replays are served by `tools/archive_ro.py`, a separate process that mounts only the archived `events/` tree, read-only. Repair record: `HYPERLIQUID_DATA/data/hub/repairs/2026-12-04-spool-torn-record/`. None of the 40 lost frames was referenced by the live run, so it stays verifiable.

**Deployment.** The model-11 run `run-1796402365521429875` stopped cleanly at 20:44:44 UTC (`recording_complete`, 39/33, 41/33, 41/55 completed/failed). `max_bailout_loss_bps = "100"` was added to `config.toml`, and `run-1796417091842369787` started at 20:44:51 on the validated image (`bellman-hyperliquid:model12`, `a70d2c678f4b`): format 13, model 12, epoch `model10-2026-11-25`, the same balances (10028.61 / 10003.96 / 10011.86 USDC), unpaused, 21 306 books on one connection after four minutes.

**Limits.**
- The entry bound holds at decision time only and looks at the top bid only. Cleanup itself is unchanged: if the direct bid collapses after entry, cleanup still sells into it.
- The later-leg guard has not fired, on a replayed tape or live. Its evidence is the unit test and the journal analysis above; the first live `planned_price_moved` should be read when it occurs. Raising `max_bailout_loss_bps` far above 10000 in `config.toml` switches both rules off.
- The later-leg guard compares limits; it does not compare what cleanup would fetch instead. After a rejection the holding is sold direct at the then-current bid.
- Thin-market routes are now skipped whether they would have won or lost. Routes through `@152`, `@244`, `@212` or `@213` made 19 attempts: 11 completed for +35.08 USDC and 8 cleaned up for −39.01. Their bail-out figures were not journaled, so how many of the wins the bound removes is unknown.
- Three of the seven re-priced losses (−9.33 USDC) were 18–70 bps below the previous leg; some would pass a 100 bps bound.
- The deploy is fix-forward only: the model-11 build rejects format 13.
- The compose healthcheck stayed "healthy" through the 95 minutes without a book; it watches the minute summary, pauses and stuck attempts, not the feed.

## Review fixes, paper model 11 — 29 November 2026

Two GPT-6.2-Astra reviews (commit `2e47671` and the whole project) were checked against the code; real findings are fixed here. The dry-run epoch `model10-2026-11-25` continues: no new epoch, accounts carried over.

**Changes.**
- **Stale hub book (model 11, format 12):** the hub resends its cached book on each subscribe, so after a reconnect an old book counted as just received for one quote age. Engine books are now aged from the hub's receipt (`_hub.received_ns`, same host clock); a book that waited longer than every age limit is dropped, because the receipt clock starts at zero with the process and cannot be back-dated further. Model ≤ 10 tapes replay unchanged.
- **Restart bookkeeping:** a delisting that ends an attempt first settles an observed fill on the old market identities, and books the attempt's cash in `cash_change` (it had been refunded, and `cash_change` no longer equalled USDC minus opening cash).
- **Write-off check:** uses the T/USDC market cleanup actually sells on; a USDC/T market no longer counts.
- **Hub silence:** only `l2Book`/`bbo` frames reset the timer (was: anything but a short pong).
- **Unclean stops:** `status.json` is also rewritten within 1 s of any order or fill event (at most once a second), so an unclean stop rolls back at most ~1 s of account activity instead of up to 60 s. Not yet exercised live: no order occurred during the rehearsals.
- **`replay --verify`:** a clean recording must reach its terminal checkpoint; the verified endpoint is printed.
- Recovery and replay accept format 12; the watchdog is disarmed during finalization; a malformed predecessor balance no longer panics.

**Checks.** All at 1 CPU on separate run folders; the live bot kept running.

| Check | Result |
|---|---|
| Release suite | 69 research tests, 6 unit tests, 1 allocation test pass, no warnings. New: a 5 s hub-resent book is fresh under model 10 and stale under 11, while a 1 ms relay stays fresh; on the production hot path (`step_hot`) the 5 s book produces no `reserved` and the 1 ms relay does; a delisting keeps an observed leg-1 fill and keeps `cash_change == USDC − opening cash`; only book frames reset the silence timer. |
| Stale-book exposure of the model-10 epoch (all three runs; dwell = bellman receipt UTC − hub receipt UTC) | 13 of 22.9 M frames waited > 1 s in the hub (worst 1114.8 s), all in two reconnect bursts; the 2026-11-28 run had none. No entry came within 37 h of one. About 145 frames waited 0.1–1 s; they were within the quote age and were not checked against entries. |
| Resume rehearsal: copy of the live pointer, manifest and status (unclean path), new image, 120 s | Format 12, epoch `model10-2026-11-25`, accounts 23/6, 24/9, 32/21 completed/failed, USDC 10023.45 / 10012.85 / 10035.52, unpaused, clean `final.json`. A second 60 s run resumed the format-12 run with the same accounts. |
| `replay --verify` of a 90 s model-11 rehearsal on the final image | Verified through sequence 9100, the terminal checkpoint. |
| `replay --verify` of that run with its journal removed | Fails: "clean recording ends before its terminal checkpoint". |
| `replay --verify` of the model-10 run `run-1795867799795806149` (28 segments, 2026-11-28 12:09 → 11-29 15:19, clean stop) on the new image | Verified through sequence 7 845 087, the terminal checkpoint: model 10 is unchanged. Four archive reads returned 503 while hub compaction replaced files and succeeded on retry. |

**Limits.**
- The deploy is fix-forward only: the model-10 build rejects format 12, so once a model-11 run exists it cannot be resumed by `:selfrecovery`.
- The hot screen still counts a resent stale book for one quote age (coverage statistics only).

## Self-recovery — 27 November 2026

Model 10 stopped accounts pausing, but the process could still stop for good. Any error, transient or not, wrote `runs/blocked.json` and left a live process waiting for an operator. Docker never restarted it, because the process was still running.

**What happened on 2026-11-10.** At 23:19 the run `run-1794334731910929226` failed with "recording overflow … sending on a full channel", and a human restarted the bot about 3 h later.
- The writer thread compressed each closed hourly segment inline while nothing drained the 4096-slot record channel. At about 90 records/s that buffer lasts about 49 s.
- Measured zstd encode times per segment (`.zst` creation to last write) had a median of 4.8 s. The maximum was 45 s on `run-1794959842940811757` and 39 s on the failed run, with the verify decode on top. The code comment had assumed 0.4 s.

**Changes.** Engine, format 11 and model 10 are unchanged.
- **Compression:** it runs on a background thread, with its duration logged. `final.json` is written before the join.
- **Retry:** a continuous run that fails retries itself after 1, 2, 4 … 30 minutes. Only the `RECORDING_LIMIT_REACHED` storage marker still blocks.
- **First summary:** the first loop iteration writes `status.json`, so recovery never needs an archive replay of a short run.
- **Delistings:** at restart, a held token that vanished, changed precision, or has no subscribed USDC market is written off (`model5.written_off`), and the attempt using it ends.
- **Hub silence:** hub pongs no longer reset the 30-second socket-silence watchdog, so silent market data reconnects.
- **Hang watchdog:** if the 50 ms main loop makes no iteration for 5 minutes, the process exits.

**Checks.** All ran at 1 CPU on a separate hub consumer, so the live bot kept running.

| Check | Result |
|---|---|
| Release suite | 66 research tests pass. The remap test now expects write-offs. A new delisting test drops the attempt, writes off B dust, writes off a token with no USDC market, then `residual_cleanup` sells A before a new `reserved`. The `live` feature builds clean. |
| Rotation smoke: 60 s segments, 600 s, reconnect at 300 s | 9 segments compressed in the background in 0.1–0.2 s each. 2 connections, 0 invalid frames, clean `final.json`. `replay --verify` exits 0. |
| Retry smoke: `channel_capacity = 2`, continuous | Every run overflowed and was retried after 60, 120, 240 and 480 s. `blocked.json` showed `retrying`, and each run had a `status.json` and resumed from it. The process stayed alive with 4 threads throughout. A normal start then recovered and removed `blocked.json`; accounts were unpaused. |
| Storage marker present | `blocked.json` showed `state: blocked` with no retry; the process waits for an operator. |
| Hub outage: network detached 6.5 min | `status.json` stayed ≤ 42 s old, and the watchdog did not fire. The bot reconnected 83 s after the network returned. |
| `replay --verify` of the live model-10 run `run-1795638379353929694` (64 segments, 64 h, all 79 completed attempts) on the new image | Exits 0: every event identical through the last record before the 2026-11-28 I/O stop. 15.8 M frames, 0 invalid, 25 connections. Final accounts match the run's last summary: 23/5, 24/8, 32/20 completed/failed. 101 min at 1 CPU. |

**Limits.**
- A delisting mid-run idles the affected account until the next restart.
- A hub with a dead upstream shows up only as climbing `connections` in the minute log; the healthcheck does not flag it.
- Startup hangs are not watched, because discovery retries by design.
- The 50 GiB recording cap still stops the bot on purpose, around late January 2027.

## Paper model 10: no permanent pauses — 25 November 2026

The model-9 epoch `local-timing-2026-11-22` (`run-1795360298968667005`) froze two accounts with `unresolved: unobservable execution`. The 500 ms account froze at 22.8 h on a third leg (book 910 ms old). The 250 ms account froze at 23.4 h on a cleanup sell (783 ms). Model 10 makes three changes, detailed in the README:
- It holds such orders until their book will be fresh on arrival.
- It books an order with no arrival evidence as a cancelled IOC.
- It settles in-flight orders on stop or restart.

All checks ran through the screener image at 1 CPU, one at a time.

- **Release suite:** 65 research tests pass, including four new ones:
  - a held later leg;
  - a held cleanup sell;
  - a book wiped while an order is in flight;
  - a restart mid-order on a fresh engine clock, both arrived and not arrived.

  Unclean recovery from `status.json` enters the same `remap → settle_interrupted → interrupt` lines in `main.rs`. The restart test covers them after a JSON round trip.
- **`replay --verify`:** the live model-9 journal, closed segments 00000–00066 (67 h), replays on the model-10 binary with every event and checkpoint identical.
- **Counterfactuals:** `replay --local-timing --execution-model N`, starting from fresh 10,000 USDC accounts. Counterfactual replays now print `attempt_ended`, `assumed_cancelled` and `execution_unresolved` to stderr. Durations and timing below come from that output. Each cell gives completed / failed and adjusted closed profit in USDC.

| Tape (segments) | Model | 100 ms | 250 ms | 500 ms |
|---|---:|---|---|---|
| live 0–66, as recorded | 9 | 47 / 31, +564.38 | 24 / 22, +511.39, **paused 23.4 h** | 7 / 2, +53.47, **paused 22.8 h** |
| live 0–66 | 10 | 49 / 27, +556.74 | 41 / 33, +513.12 | 28 / 28, +504.05 |
| live 0–26, control | 9 | 14 / 7, +188.21, **paused 22.8 h** | 40 / 30, +518.76 | 20 / 10, +337.34, **paused 22.8 h** |
| live 0–26, ages 300 ms | 10 | 0 / 4, −1.06 | 0 / 1, −0.45 | no entry |
| 11-17 0–94 (22 November table) | 9 | 34 / 17, +16.01 | 28 / 22, +17.45 | 30 / 7, +29.58 |
| 11-17 0–94 | 10 | 34 / 17, +16.01 | 27 / 20, +27.06 | 30 / 7, +29.39 |
| 11-07 0–47 | 10 | no order | no order | no order |

**Liveness.** No model-10 row has a pause, and none ends with an attempt open.
- The longest model-10 attempt took 9.5 s; live model 9 took 8.9 s. Holds emit no event, so attempt duration is their upper bound. The healthcheck's 30-minute limit leaves a wide margin.
- On the live tape the 250 and 500 ms accounts last finished an attempt at 64.4 and 66.1 h. The 100 ms account, never at risk, last finished at 66.1 h.
- The control reproduces the freeze on the same tape. Its two paused accounts kept an attempt open for 4.2 h until the prefix ended, and the healthcheck flags both conditions.
- The stress row tightens freshness to 300 ms. Entries that pass now end in cleanup, and at 500 ms the first-leg gate blocks every entry. Nothing sticks.

**Effect on outcomes.**
- **100 ms:** where nothing froze, results are unchanged. The 11-17 row is identical, and the live tape differs by two attempts.
- **250 and 500 ms on 11-17:** small changes. A held leg waits for a fresh frame, whereas model 9 submitted it blind and was rescued by a frame arriving in flight.
- **Assumed cancellations:** zero in every replay, even with 54 hub connections on the live tape. No order was in flight across a reconnect, and the holds caught every stale arrival.
- **Evidence per rule:** the hold is validated on real data. Assumed cancels and stop/restart settling never fired in a replay, since a single run contains no restart. They rest on the unit tests and the restart smoke below, and live operation will exercise them.
- **Waiting is not a pause:** a cleanup can still wait without limit for a fresh book or liquidity. It resumes on the next frame. Only the healthcheck shows it, after 30 minutes.
- **11-07:** under local timing no entry survives the roughly 1 s entry check. The tape has 180 positive episodes in 48 h, and none of the 15 checks became an order. It shows only the absence of a freeze. The model-7 freeze on that tape was a first leg, which model 8 already gates.

**Cause and caveat.**
- Model 9 did not freeze on the 11-17 tape but did on 11-23. Freezes need a trading burst on quiet books, not local timing alone.
- On both tapes trading is a rare burst. On the live tape nothing trades before 22.7 h (11-23, about 13:50 UTC). 57 of the 76 attempts at 100 ms fall in 18–24 h, and so does nearly all of each account's roughly +500 USDC. On 11-17 every attempt falls in 78–84 h, except one at 94 h.
- The live burst is the same window in which both live accounts froze. This is paper accounting and not evidence of profitable arbitrage. Its route concentration (USDC → USDE → HYPE → USDC) is a separate investigation.
- Replays ran at about 1.7–1.9 minutes per hourly segment.

**Restart smoke and deployment.** The smoke ran in `runs/m10-smoke`, shortened from the planned hour because the tapes trade only in rare bursts.
- **Format-11 run:** 600 s with a forced reconnect at 300 s. It had 2 connections and 0 invalid frames, wrote `recording_complete`, and its `replay --verify` exits 0.
- **Clean restart:** a restart in the same directory restored all three accounts with identical balances and no pause.
- **Unclean stop:** a run killed after its first minute summary resumed from `status.json` and ended clean, with no pause.

Deployment followed the smoke:
- The old screener was stopped cleanly (`recording_complete = true`). Its accounts stay on disk.
- Epoch `model10-2026-11-25` (predecessor `run-1795360298968667005`) started at 10,000 USDC per account.
- Its image has the same `SOURCE_SHA256` as the validated replay image. The pre-deploy image is kept as `bellman-hyperliquid:m9`, but it cannot read format 11.
- The healthcheck reported healthy on its first check after the first minute summary.

## Local paper timing calibration — 22 November 2026

The training journal `spot-live-20260930-1350` yields six comparable prepared-to-terminal forward IOC times of 1,437, 1,576, 1,310, 1,829, 1,830, and 1,388 ms. Four other resolutions were classified separately: a post-only cancel, deliberately noncrossing IOC, discarded-response probe, and recovery unwind. The last included forward order was confirmed before the controlled stop. Two back-to-back cycle transitions gave 967 and 908 ms from previous completion to the next entry estimate. These are proxies for the local entry check and revaluation.

Held out the later session `spot-residual-20260930-153531` (six forward IOCs, two cleanup sells). Fixed 500 ms confirmation had **698 ms mean absolute error**. The deterministic empirical draws had **318 ms** error and all eight predictions were slow. Averaging the absolute errors over every possible individual training draw gives **368 ms**. The production fill calculation at an assumed 250 ms arrival matched **8/8 quantities and 6/8 VWAPs**. The other two paper prices favored the strategy: HYPE buy 86.023 vs 86.028 actual, HYPE sell 86.038 vs 86.037. The comparison uses the last locally available book at modeled arrival. Apparent first exchange fill minus local send was 589–743 ms and includes unknown inter-clock offset. The sample contains only fully filled orders. It cannot calibrate the surviving-depth fraction or congestion tails.

The frozen November model-8 run `run-1794959842940811757` covers closed segments 00000 through 00094, starting from its original 10,000 USDC per account. Each timing comparison processed 25,538,223 frames and accepted 25,517,972 book updates. Ordinary strategy entries were enabled throughout. Each row is an independent account.

| Surviving size | Arrival ms | Completed / failed / excluded | Cleanup orders | Cash change USDC | Adjusted closed profit USDC |
|---:|---:|---:|---:|---:|---:|
| 100% | 100 | 34 / 17 / 0 | 58 | +19.42 | +16.01 |
| 100% | 250 | 28 / 22 / 3 | 71 | +22.77 | +17.45 |
| 100% | 500 | 30 / 7 / 3 | 51 | +34.68 | +29.58 |
| 75% | 100 | 25 / 23 / 0 | 63 | +20.57 | +17.38 |
| 75% | 250 | 21 / 28 / 3 | 82 | +28.51 | +22.37 |
| 75% | 500 | 22 / 75 / 2 | 107 | −7.15 | −10.51 |
| 50% | 100 | 15 / 41 / 3 | 76 | +10.26 | +6.24 |
| 50% | 250 | 12 / 42 / 3 | 70 | +10.18 | +6.24 |
| 50% | 500 | 13 / 82 / 2 | 104 | −34.31 | −37.47 |

All nine accounts ended with zero unresolved exposure. The primary 250 ms account at 100% surviving size submitted 233 orders. Median quantity age at arrival was 247 ms, p99 593 ms. The USDC → USDE → HYPE → USDC route contributed +16.93 of the +17.45 USDC. At 500 ms arrival that route alone went from +29.57 to −34.02 USDC when surviving size fell to 50%. The scenarios select different attempts and carry different inventory, so profit need not vary monotonically. These are paper sensitivity results.

The original model-8 replay verified every journal event on this prefix and reproduced +21.6840922301386 USDC adjusted at 250 ms (59 completed, 34 failed, 7 excluded). An independent 75-second model-9 direct-feed run accepted 4,925 books with zero invalid frames. Its verified replay matched all 42 report fields. The all-features release suite passed 85 checks. Normal Compose startup restored all three accounts exactly from the new `local-timing-2026-11-22` epoch checkpoint.

## Initial paper smoke — 28 September 2026

- Ten-minute smoke: `runs/smoke-final/run-1790622687314035991`, beginning at 19:11:27 UTC, 600.0016 seconds of monotonic engine time, clean exit 0. Controlled reconnect at approximately 300 seconds; two successful connections.
- Smoke image: `sha256:23f820a155e24c7e8ad8e10ee70cbaea3a6dedfd0843115638c4bbfb054f1376`. Exact Rust source hashes are in its manifest.
- `runs/smoke-final/replay-verified.json` and `replay-comparison.json`: the newer release replayed every event without divergence and reproduced all **27** engine-report fields exactly, including accounts, shadow liquidity, route statistics and timing histograms.
- `runs/discovery-validation.json`: 503 tokens, 330 listed markets, 29 subscribed markets, 210 bounded routes. All 210 routes contain USDC. Context arrays are joined/validated by explicit identity, not position.
- `runs/smoke-final/cpu-samples.jsonl`: cgroup CPU evidence. This smoke used **0.1 CPU**, `cpu.max = 10000 100000`, applied using the central CPU helper to this project's container only. Memory ceiling was 512 MiB; the later 1-CPU change is recorded below.

That release's startup/recovery code additionally buffered metadata reads, handled insufficient space before a new manifest without a restart loop, and followed a durable current-run pointer across backward UTC jumps. These cold-path fixes were validated with release tests and the deployment/recovery check; the smoke's feed, hot calculation, paper rules and recorded timing engine were unchanged. No older smoke is represented as evidence for a changed trading model.

## Release checks

`docker compose --profile tools run --rm check` passed **33 release tests** with the locked dependencies (31 research checks, one channel-overflow check, one allocation-counted benchmark). Coverage includes:

- Saved metadata's 210 cycles, all 210 simultaneously observable in a controlled book, duplicate display names, unequal context arrays, valid rotation/direction/closure and explicit inventory ceilings.
- Overlapping profitable routes, a moving one-market quote with no arbitrage, a 4.6-bps return rejected by the strict 5-bps threshold, and the full-pass Bellman–Ford diagnostic.
- Separate BBO/depth clocks, stale depth, acknowledgements/pongs, malformed values/crosses, null/empty sides, and older cross-channel observations.
- Exact 249/250/500-ms boundaries, no quote admitted after an arrival deadline, and preservation of real processing delays through replay.
- Decimal balances, fractional fees, lots/price increments, minimum notionals, fixed IOC tolerance, reservations, partial fills, unwinds, residual exposure and dust.
- Finite shadow liquidity under repeated snapshots and preservation of consumed capacity across restarts.
- Positive episode boundaries without grace inflation, unobservable arrivals, unresolved restart exposure, wall-clock jumps, backward-clock recovery, queue overflow, recording cap and disk errors.
- Live-engine/replay equivalence on synthetic profitable and failing executions, plus exact replay of the public smoke recording.

No live paper attempt occurred during the quiet smoke; execution paths are validated by deterministic synthetic scenarios, not claimed live fills.

## Performance

The allocation-counted numeric benchmark evaluated 200,000 changing inputs against the saved 29-market/210-route topology: **zero hot allocations**, p50 578 ns, p95 1,231 ns, p99 1,663 ns in that measurement (`cpu.max = max 100000`). This measures only the arithmetic kernel, with preallocated inputs/output. It is not a network-to-decision benchmark. Scheduling/cache effects explain why a live worker's measured duration differs.

Ten-minute public workload, 13,825 frames, including acknowledgements and pongs:

| Measured stage | p50 | p95 | p99 | Maximum |
|---|---:|---:|---:|---:|
| Receipt to hot result | 0.119 ms | 0.399 ms | 1.382 ms | 30.010 ms |
| Numeric worker duration | 2 us | 13 us | 25 us | 0.912 ms |
| Receipt to completed decision | 0.300 ms | 1.197 ms | 2.785 ms | 98.761 ms |
| Receipt to cold processing start | 0.251 ms | 1.125 ms | 2.673 ms | 98.696 ms |
| Cold processing | 34 us | 127 us | 249 us | 94.112 ms |

Percentiles have one-microsecond histogram resolution; raw timestamps remain nanoseconds. The host also ran other workloads and release builds during collection. These measured tails include that contention and the CPU quota. They do not meet the obsolete prototype's unsupported 150-us p99 target. The assumed 250+250-ms network delay remains separate from measured local processing.

The sampled 183.30-second CPU interval consumed 1.8903 CPU seconds: **1.03% of one core**, below the 10%-of-one-core ceiling. Observed Docker memory was about 5.8 MiB. Cgroup throttling did occur; a low average CPU load does not eliminate burst scheduling delay.

## Coverage and outcomes

- 13,676 accepted book updates; three older observations rejected; zero malformed books. The hot worker performed 507,794 affected-route evaluations, and the cold evaluator 453,680 evaluations including health/depth expiry.
- Only **30/210 routes** had any jointly fresh price interval. Total joint route observation time was 3,194.78 route-seconds: **2.54%** of all 210 route-time combinations. This is price coverage, not proof of executable depth coverage.
- The two HYPE/USDT0/USDC triangle directions each had 149.02 seconds of price coverage. Their best observed fee-net returns were approximately -14.78 and -13.84 bps.
- In a 36-snapshot HYPE sample, median full-depth receipt spacing was 5.341 seconds and exchange-time spacing 5.389 seconds. BBO receipt spacing was about 201 ms. Nine selected markets returned empty-sided full snapshots throughout the full run. These are observations from this endpoint/run, not universal exchange cadence guarantees.
- Zero positive fee-net episodes, entries, completed cycles, failed cycles or unobservable attempts. Each independent paper account retained 10,000 USDC with no reserved funds or residual inventory. This does not establish the absence of rare opportunities.
- Two UTC receipt-clock backsteps were recorded: 155.239 ms and 10.645 ms. Monotonic ordering and durations stayed valid; replay reproduced the same outcomes. Exchange-to-local timestamp differences must not be interpreted as pure network latency.
- Run files occupied **13,438,967 bytes** (about 12.82 MiB), including metadata and reports. At that workload, the rough recording rate is 1.80 GiB/day; future activity can change it. The 50-GiB cap is enforced rather than deleting old evidence.

The one-second freshness settings intentionally leave many intervals unobservable. Use `replay --quote-age-ms ... --depth-age-ms ...` to study sensitivity, retaining explicit assumptions. Lengthening freshness creates a different research model; it does not prove the old depth was executable.

Follow-up: the [independent depth-feed check](DEPTH_FEED_CHECK.md) identified the subscription-mode cause of the slow cadence. The server defaults the current subscription to `fast: false` (twenty levels); an independent `fast: true` subscription delivered five levels with a 0.536-second median interval. That diagnostic left the production feed unchanged.

## Operation and follow-up

At 19:48:10 UTC on 28 September 2026, the user requested a **1-CPU** limit. The central policy override and Compose configuration were updated, and the running container reported `cpu.max = 100000 100000`, without restarting. The change is recorded in `runs/cpu-limit-changes.jsonl`. The smoke measurements above remain measurements at 0.1 CPU; the ongoing run's startup manifest predates this live quota change.

The persistent service is `bellman-hyperliquid-screener`, with three independent paper accounts and this project's `runs` bind mount. Its first launch encountered an /info timeout, then recovered under restart-on-failure. Initialization is not counted as a healthy recording interval.

Initial deployed image: `sha256:682a2af5f4f5662c7199a9de39665bfe6b291aaf1171185811c1ec708d0b7cf0`. Its embedded source hashes matched the Rust source and Cargo files at that cutover. A controlled cutover at 19:26:57 UTC recovered the completed `runs/run-1790623344011165116` segment into `runs/run-1790623621537561730`. Every restored account field matched the prior final report, including **635 shadow levels per account**; evidence is `runs/restart-comparison.json`. The current pointer was moved to the new segment. New books, durable records and minute reports were verified after recovery. That image also verified the ten-minute recording, saved as `runs/smoke-final/replay-final-image.json`.

The in-chat daily follow-up `hyperliquid-spot-research-coverage` separates gaps, price/depth coverage, modeled accounts and unresolved exposure, and leaves the screener running after the review milestone. The first near-day review is recorded in [OBSERVATION_REVIEW.md](OBSERVATION_REVIEW.md); seven healthy recording days have not been established by this validation log. Docker and the host must remain available; the app must be available for scheduled reviews.

Historical evidence remains in `review/external-prototype-review.txt`, `historical-binance-measurement.txt`, `hyperliquid_spot_snapshot.json`, and `prototype-before-hyperliquid.zip`. The earlier unbuffered startup attempt under `runs/smoke/` contains only a partial metadata file and is excluded from healthy market evidence.

## Fast-depth deployment

At **20:32:13 UTC on 28 September 2026**, the service was recreated with image `sha256:3937a7755e0f1c9e938ae9e56d898611625a8a31c12cdf556f4fd453178e582c`. Run `runs/run-1790627540148211239` began at approximately 20:32:20 UTC after verifying and restoring the previous journal. The central **1-CPU** quota remains in effect.

- `l2_fast = true` is recorded explicitly in the new manifest. All **29** depth acknowledgements confirm fast mode, and received books contain at most **five levels per side**. The deployment's source hashes match the local Rust/Cargo files.
- All three restored account states matched the prior final report field for field, including balances and shadow liquidity. Each retained 10,000 USDC. Evidence: `runs/fast-depth-cutover.json`.
- **37 release tests passed**: 34 research checks, two transport/configuration checks and the zero-allocation hot benchmark. New checks cover explicit fast subscriptions, old configuration defaults, replacing old deeper books, refusing fills beyond the five visible levels, and retaining consumed liquidity when a price leaves a truncated window. Both bid/ask sides and five/twenty-level modes are exercised.
- New manifest format 2 selects the corrected shadow model. Format 1 retains its historical pruning semantics for faithful replay; missing `l2_fast` means slow mode. The old ten-minute recording still verifies, and its complete report matches the prior result (`runs/fast-depth-legacy-replay.json`).
- The first **180.103 seconds** of live fast-mode input were copied as a fixed, read-only prefix and replayed. All **15,327 records** verified, and all **27** report fields matched the live minute report exactly. Evidence: `runs/fast-depth-replay-check/verification.json`, its source manifest/records, `status-reference.json` and `replayed.json`. This validation did not interrupt collection.
- A sample of **195 HYPE depth snapshots** after startup gave a median receipt interval of **548.2 ms**, p99 **792.2 ms**, and median exchange-time interval **541 ms**, with at most five levels per side (`runs/fast-depth-live-cadence.json`).
- The three-minute report contains **11,723 frames**, **11,656 accepted books**, zero invalid frames, one connection, and **384,138 route evaluations**. Receipt-to-decision p50/p99 were **0.551/1.653 ms**; receipt-to-hot p50/p99 were **0.162/0.642 ms**.
- Joint fresh-price coverage reached **13.98% of all 210 route-time combinations**; 30 structural routes had observable prices. The earlier slow-feed segment was around 2.7%. These are different short observation windows, not a controlled profitability comparison; empty markets still limit coverage, and price coverage does not guarantee executable depth.
- No positive fee-net episodes or paper attempts occurred in this initial fast sample. CPU was approximately 1.9% of one core and memory approximately 8 MiB at the sampled check. The service remained running with zero unexpected restarts.

The one-second quote/depth limits, configured fees, IOC tolerances, latency scenarios and paper funding were retained. Deeper slow prices are never merged into a fresh five-level execution book. The scheduled coverage review should distinguish slow-format-1 and fast-format-2 segments rather than pool their timing and execution assumptions.

## Second-review fixes: format 3

Completed on 28 September 2026. Existing modules implement durable clean-checkpoint recovery, explicit failure blocking, generation-scoped reconnects, separate cash/inventory reporting, confirmed-dust continuation, one-shot execution deadlines, forced diagnostic replay and separate depth coverage. No dependency or production service was added. The numeric hot kernel is unchanged; `hot.rs` only recognizes the new reconciliation control event.

**Validation:** 46 release checks passed through Docker Compose: 42 research tests, three transport/configuration checks and the allocation-counted numeric benchmark. Checks use production fees for the partial-fill dust case; resulting balances are 9,999.94604798 USDC plus 0.0006 token units. Dust is retained, never refunded. Tests also cover reserved/pending state in a clean checkpoint, explicit refusal to reconcile unknown exposure, depleted shadow remapping, removed unreferenced markets, missing referenced assets, legacy unobservable migration, budget/mark guards and a forced negative-return cycle.

The format-1 ten-minute historical recording and the saved format-2 fast prefix both verified, with complete reports exactly matching their saved references. New checkpoints reject inconsistent terminal records/reports. The final image verified every event of the new format-3 smoke run and its entire report matched the recorded final report.

**Public smoke:** `runs/run-1790631216054513033` ran for **600.001415494 seconds**, starting at approximately **21:33:36 UTC**, with a controlled reconnect at 300 seconds and a clean exit code 0. It received **38,592 frames / 38,443 accepted books**, evaluated **1,258,134 routes**, and recorded **two connections**, zero malformed frames, zero positive episodes and zero live paper attempts. Both initial cutover and subsequent clean restart preserved every account field, including shadow levels. Each independent account retained 10,000 USDC.

| Measurement | Result |
|---|---:|
| Effective CPU quota | `100000 100000` — 1 CPU |
| Receipt to decision, p50 / p95 / p99 | 0.550 / 1.219 / 1.560 ms |
| Receipt to hot, p50 / p99 | 0.155 / 0.511 ms |
| Queue age, p50 / p99 | 0.526 / 1.532 ms |
| Cold processing, p50 / p99 | 0.023 / 0.152 ms |
| Numeric hot kernel, p50 / p99 | 401 / 1,123 ns |
| Hot allocations over 200,000 updates | 0 |
| Controlled one-shot timer dispatch lag | 1.520 ms; one sample, same 1-CPU quota |
| Sampled live CPU usage | 0.72–1.20% of one core |
| Sampled live memory | approximately 9 MiB |
| Recording volume, including metadata/reports | 29,043,877 bytes |
| Short-window volume extrapolation | 3.90 GiB/day; about 12.75 days remaining under the cap |

There were no live order deadlines to measure: the production deadline histogram has **zero samples**, not demonstrated zero latency. The one-shot check is a controlled scheduling measurement. The separate numeric benchmark is not end-to-end latency. The storage projection is activity-dependent and must be refreshed during observation reviews.

All **210 structural routes** remain in the graph; **30** were priced during this run. Fresh-price coverage was **14.07% of all structural route-time**, versus **10.06% executable-depth coverage**. Within the 30 routes ever priced, depth coverage was **70.40%**. These denominators include the reconnect gap. The remaining 180 routes were associated with observed empty markets and stay subscribed for reactivation. Depth coverage is still not proof of a real exchange fill.

**Execution on recorded public data:** forced replay of `107B>207S>166S` at 100 USDC completed once in each 100/250/500-ms scenario. Each showed **-0.96319737 USDC cash change**, **0.8155604450702 USDC indicative residual value**, and **-0.1476369249298 USDC cash-plus-mark change** at the final available marks. These are separate diagnostic alternatives, not discovered opportunities or additive profit. Normal entries were disabled; actual fees, rounding, reservations, shadow liquidity and deadlines remained active.

**Operation:** a separate storage-cap test stayed running in a visibly blocked state with zero restarts, without beginning discovery. A test using `review/2026-09-28-second-fixes/offline-compose.yaml` disabled networking for a disposable instance of the existing service: metadata connection failures retried with 1/2/4/8/16-second backoff rather than permanently blocking or resetting accounts. Both test containers were stopped and removed. No shared Docker daemon or XEMM service was restarted.

The smoke candidate was followed by two narrowly scoped startup safeguards: pausing historical unobservable accounts during remapping, and retrying transient metadata outages. Its feed, detector, timer and fill code did not change. The final image replayed that recording exactly, passed the full release suite, passed the offline-startup probe and restored all checkpoint fields. Source differences are recorded in `runs/review-fixes-validation/clean-restart.json` rather than claiming that different builds are identical.

Continuous service resumed at **21:46:21 UTC**, image **`sha256:f27cb87991c15909fcbd4dbafcb0d6afec7ac93ba044cae1d5be392f305bcd8c`**, run **`run-1790631982022891512`**, with `unless-stopped`, 512 MiB and the central 1-CPU policy. Its source hashes matched the workspace at that cutover. The first minute received 3,929 frames / 3,867 books with zero malformed frames, p99 receipt-to-decision 1.481 ms, no paused/guarded accounts and no unexpected restarts. Its manifest's complete restored accounts equal the smoke's final accounts. Startup through checkpoint recovery, fresh metadata and manifest creation took approximately 0.78 seconds by UTC timestamps; this includes network discovery and is not an isolated recovery benchmark.

Compact test/build/benchmark evidence is in `review/2026-09-28-second-fixes/`; recordings, exact replay outputs, cutover/restart comparisons, diagnostic journal and machine-readable summary are in `runs/review-fixes-validation/`. The subsequent near-day recovery benchmark is in [OBSERVATION_REVIEW.md](OBSERVATION_REVIEW.md); periodic checkpoint infrastructure was not added. Exchange execution and fee rounding had not been measured at this public-only stage; later bounded live results appear below.

## Execution observability: format 4 and independent epoch

Completed on **30 September 2026 local time**. Format 4 uses the shared traded-side execution selector for estimates, preparation, arrivals and unwinds. Fresh quotes outside fixed limits establish zero fills; sufficient top-level quantity supports bounded execution. Opposite-side differences do not invalidate coherent traded-side L2. Changed BBO is never merged into older depth. Unknown remainders, including beyond a truncated L2 view, remain unobservable. Each result records its source and distinct price/quantity clocks. The numeric hot kernel and dependencies are unchanged.

**52 release checks passed through Docker Compose** (48 research, three configuration/transport and one allocation check). They cover the recorded price/quantity failures, both order directions, limits, stale quantities, unknown deeper remainders, no shadow consumption on unknown fills, observed removal/replenishment, 250/500-ms boundaries, later-quote exclusion, format-4 replay and epoch funding/recovery. Historical formats 1–3 verified; their complete report fields matched saved references. A same-ID epoch with only 9,500 USDC in the test remains at 9,500 after recovery; an older reused ID and a damaged predecessor checkpoint are rejected.

**Representative public input:** two fixed 40-second windows from `run-1790631982022891512` include the 09:49 and 16:15 UTC failures on 29 September. Their original observations and processing/completion clocks are retained, with fresh accounts and an explicit synthetic connection start. Normal-entry comparisons may enter at different times under the changed eligibility rule. They are counterfactual, not revisions of the original accounts.

Matched-entry forced diagnostics at 1,000 USDC on `107S>150B>255B` isolate the execution changes:

| Window / latency each way | Model 3 | Model 4 |
|---|---|---|
| 09:49 / 100 ms | Unknown second-leg fill; account paused | Observed zero fill, followed by unwind; cash change −0.54693142 USDC |
| 09:49 / 250 and 500 ms | Observable unwind; cash change −0.54693142 each | Observable unwind; same cash change each |
| 16:15 / 100 and 250 ms | Unknown fill; accounts paused | Full cycles complete, with cash change **−2.03743310 USDC each** |
| 16:15 / 500 ms | Partial fill, unavailable unwind, retained inventory | Observable unwind; cash change **−1.71911690 USDC** |

These show improved measurement, including losing outcomes. They neither establish live fills nor promise all future attempts are observable. A separate negative-edge forced replay completes once per scenario with cash change −0.95027014 USDC each; residual inventory remains separately marked. An independent Python Decimal audit checked **34 confirmed fills**, all account/token conservation, configured fees, quantity increments, budgets, fixed limits and confirmation times; **27** format-4 arrivals also passed source-clock causality checks. Scenarios are alternatives and never summed.

**Ten-minute public smoke:** `runs/format4-smoke/run-1790722781878884572`, manifest UTC **2026-09-29 22:59:41.879** to terminal UTC **23:09:41.859**, **600.002091989 monotonic seconds**. UTC and monotonic durations differ slightly; UTC is not used for scheduling. One controlled reconnect produced two connections. **40,380 frames**, zero malformed books; exact event verification and the complete replay report matched the recorded final report.

| Measurement | Result |
|---|---:|
| CPU quota | 1 CPU, `100000 100000` |
| Receipt → decision p50 / p95 / p99 | 0.551 / 1.278 / 1.913 ms |
| Queue age p50 / p99 | 0.521 / 1.866 ms |
| Cold processing p50 / p99 | 0.026 / 0.199 ms |
| Hot kernel p50 / p99, separate 1-CPU benchmark | 421 / 1,433 ns |
| Hot allocations over 200,000 evaluations | 0 |
| Live paper deadline samples | 0; no measured live dispatch-lag percentile |
| Sampled smoke CPU / memory | 0.56–1.32% of one core / approximately 8.2–8.5 MiB |
| Smoke recording volume | 29,554,574 bytes; short-window projection 3.96 GiB/day |
| Fresh-price coverage, among 30 priced routes | 97.98% |
| Full-L2 traded-side coverage, among those routes | 76.63% |
| Fresh-price / full-L2 coverage, all 210 structural routes | 14.00% / 10.95% |

The smoke recorded **five positive fee-net episodes**, peaking at **+4.4674 bps**, below the strict >5-bps entry threshold even before additional size/rounding costs. All accounts retained 10,000 USDC with no attempt. The 180 dormant routes remain subscribed. Coverage is from a different window and model than prior smoke runs; it is not a controlled improvement estimate. General BBO availability is not full-L2 coverage.

**Cutover:** the predecessor `run-1790631982022891512` shut down cleanly at terminal sequence **8,277,195**. Independent validation bound its complete accounts/shadow state to the durable terminal checkpoint and confirmed unchanged balances, reservations, holdings and pending fills. Those old unresolved accounts remain archived. A separately funded epoch **`bbo-ioc-v4-2026-09-30`** began in `run-1790723514787134963`; a controlled restart then restored every account field and the nonempty shadow ledgers into **`run-1790723635423981499`** without additional funding. The same-ID command is idempotent; ordinary startup also restores the epoch.

That cutover used image `sha256:66569e843ca1ba4e1fed1bc7685d4ba4639cc43829d3963931478e5b3fd0468c`, 1 CPU, 512 MiB and `unless-stopped`. Embedded Rust/Cargo hashes matched the workspace at deployment. The first two minutes after restart received **7,365 frames**, zero malformed books, p99 decision **1.960 ms**, and three unpaused 10,000-USDC accounts. No new-epoch paper entry was observed in that short interval. The daily follow-up was updated to separate execution sources, epochs and old unresolved exposure. Recording occupied about **4.60 GiB** under the 50-GiB cap, approximately **11.45 days** remaining at the smoke rate; host disk had about 305 GiB free. These are dated, activity-dependent projections.

Compact release/benchmark/accounting/cutover evidence is in `review/2026-09-30-execution-model-4/`. Raw smoke data, fixed windows, counterfactual reports, diagnostic journals and runnable independent checks are in `runs/format4-validation/` and `runs/format4-smoke/`. These public-data checks do not establish actual exchange fills, latency or profitability. Later real-order measurements are separate from these paper epochs.

## Bounded mainnet spot execution (30 September 2026)

Implemented the optional live feature without changing the continuous paper service or sibling XEMM stack. Default builds reject live dispatch; the live-capable build requires an explicit command, acknowledgement, session ID and finite limits. The real-money validation used a funded mainnet subaccount and did not invoke production `live run`.

Evidence: `runs/live/spot-live-20260930-1350`, plus the compact public summary and independent calculation in `review/2026-09-30-bounded-live/`. The tested image was `sha256:239079ce1ca4af768d99507daea89ce55c8d8f9d6264df92f861a9184bbfdeaa`. The validation began at **2026-09-30 13:50:01.197 UTC**; its observer recording is `market/run-1790776201245026090`. Explicit recovery/cleanup used `market/run-1790776711999148173`, beginning at **13:58:31.999 UTC**. The interval between processes held confirmed HYPE exposure deliberately; its price change is part of the final result, not triangle profitability.

| Check | Observed result |
|---|---|
| USDC → HYPE → USDT0 → USDC, up to 50 USDC | Three confirmed full IOC legs; one completed cycle |
| USDC → USDE → HYPE → USDC, up to 50 USDC | Three confirmed full IOC legs; one completed cycle |
| Post-only place/cancel | Resting order observed, canceled, zero fills |
| Deliberately non-crossing IOC | Definitive zero-fill rejection, unchanged balances |
| Lost acknowledgement | First USDE-leg response discarded; original order recovered without resubmission |
| Interrupted first leg | Confirmed purchase preserved across process exit; read-only reconciliation followed by explicit reverse IOC |
| Final exposure | No open orders, pending orders or live runner; confirmed subminimum inventory retained (later found to contain whole lots) |

The successful session used **11 signed actions and eight actual fills**. A separate Python Decimal calculation read raw WebSocket/REST fill observations, checked each fixed limit and quantity, and reproduced final balances to token precision. No hypothetical fill or initial-funds restoration was used.

Final actual balances: **71.50019996 USDC**, **0.02880303 HYPE**, **0.73474002 USDE**, **0.00105553 USDT0**. USDC cash changed by **−3.50879565**; fresh bid marks valued the retained subminimum inventory at **3.223148286179 USDC**, giving an **indicative total change of −0.285647363821 USDC**. Marks were fresh by 189–393 ms. These are indicative values, not realized cash; the later audit below demonstrated that whole lots could be sold through `FrontendMarket`. This result includes the two forced triangles and the interrupted-purchase unwind; it is execution validation, not an arbitrage-performance claim.

| Local measurement, validation process | p50 | p99 | Samples |
|---|---:|---:|---:|
| Receipt to completed detector decision | 0.448 ms | 1.188 ms | 2,111 frames |
| Queue age | 0.420 ms | 1.167 ms | 2,111 frames |
| Order submission to HTTP response | 997.956 ms | 1,134.601 ms | 9 orders |
| Prepared order to terminal fill/balance confirmation | 1,434.304 ms | 2,850.208 ms | 9 resolutions |
| Execution-journal durable write | 3.040 ms | 7.391 ms | 77 events |

The confirmation distribution includes the canceled and zero-fill probes; it is not matching-engine latency or a service guarantee. Cleanup's single reverse order returned in 965 ms and reconciled in 1,035 ms. All one-off execution containers inherited **1 CPU**, `cpu.max = 100000 100000`, and 512 MiB. Native CPU utilization was not captured; the independent continuous screener was sampled at 0.70–1.20% of a core. Live artifacts occupied **9,977,379 bytes** before later analysis outputs. Public-smoke CPU/volume evidence is saved separately. No synthetic latency was imposed on real execution, and no paper-timer lag sample is inferred from the absence of live simulated deadlines.

Before this successful session, `runs/live/spot-live-20260930-1340` exposed an instrument problem: direct streaming serialization issued many small writes on the Windows Docker bind mount. The quote-age guard prevented order submission, and spot balances stayed exactly **75.00899561 USDC**. The journal now encodes one record into a buffer before writing and syncing. The old intent was explicitly reconciled with the venue as absent and its session closed without refunding or replacing accounts. The failed observer shutdown also identified a missing terminal checkpoint; the live observer now uses the existing durable terminal checkpoint contract. Both failed evidence and corrected evidence remain preserved.

Release validation passed **68 tests**: 48 existing research checks, the unchanged allocation-free kernel test, and 19 transport/signing/live checks. These include actual-fee ledger conservation, duplicate/invalid fills, partial terminal recovery, lost-response recovery without submission, account locking, metadata identity remapping, durable-write failure and preservation of reservations. Original historical formats **1–4** verified, and both successful native observer recordings verified with zero paper accounts. Later clock-domain instrumentation excludes cross-process confirmations from latency distributions rather than fabricating a zero delay; CPU counters are included in future live reports.

The continuous service remained running in epoch `bbo-ioc-v4-2026-09-30`, with all three 10,000-USDC paper accounts intact. Real-account balances, forced-test outcomes, retained dust and public/paper observation epochs remain separate.
The final 60.0018-second public smoke (`runs/live-build-validation/public-smoke/run-1790778754041345606`) included one controlled reconnect, 5,198 frames, a clean terminal checkpoint and a verified replay. Of 210 structural routes, 30 received prices; among those, accumulated fresh-price coverage was 85.09% and full-L2 coverage 46.65%, including startup/reconnect downtime. Terminal instantaneous coverage is zero because Stop invalidates books. Receipt-to-decision p50/p99 was 0.466/1.380 ms; queue p50/p99 was 0.432/1.350 ms. There were no paper execution deadlines, so timer lag remains unsampled. Recorded volume was 4,531,739 bytes; sampled CPU was 1.57% of one core with 5.824 MiB resident usage. This smoke ran independently and did not replace the continuous paper epoch. The default image tag is restored to a build without the live feature; the optional validated capability remains explicitly buildable.

## Residual sizing and immediate real cleanup (30 September 2026)

The original report classified all retained inventory as dust and treated it as untradeable; both conclusions were too broad. Its 0.02880303 HYPE included two whole 0.01 lots; its 0.73474002 USDE included 73 whole lots. Each attempt had sold only its own acquired HYPE, and a fixed USDE purchase left unnecessary intermediate inventory. Read-only venue records confirmed subsequent manual `FrontendMarket` sells of 0.02 HYPE and 0.73 USDE, both with `reduceOnly=false`. Those external sales remain separate from the original bot session.

Live accounting **version 2** pools confirmed strategy holdings and trims intermediate purchases backward from downstream lots. It includes opening marked inventory in the loss baseline and debits net consumption of opening inventory from estimated cash profit. Cleanup sells all remaining whole lots directly to USDC, with a fixed 50-bps limit, at most two submissions per token and a durable 120-second deadline. Ordinary order minimums and paper formats 1–4 are unchanged. `FrontendMarket` is an observed venue capability; the public [order request documentation](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint) still enumerates Alo/Ioc/Gtc. The exception is therefore restricted to confirmed residual sells and validated below, not generalized to opening orders.

**Actual retest:** `runs/live/spot-residual-20260930-153531`, tested image `sha256:ab8f0f7adb7a69b45c200226ab8be4e25d37025b5c51db84fd18248b4c31bbf9`. Public/account observation began at **15:36:15.780 UTC**; exchange fills ran from **15:36:24.379 to 15:36:36.429 UTC**. Both triangles completed once, within the 50-USDC allocation, 5-USDC loss stop and 32-action allowance. There were **8 signed orders, 10 actual fills, no unresolved outcomes and no open orders** on the independent post-run account check. No production run was started.

| Order | Requested = actual quantity | Fill price / VWAP | Fixed limit |
|---|---:|---:|---:|
| Buy HYPE with USDC | 0.58 HYPE | 86.028 | 86.040 |
| Sell HYPE for USDT0 | 0.58 HYPE | 86.037 | 86.020 |
| Sell USDT0 for USDC | 49.86 USDT0 | Three fills at 0.99935–0.99937 | 0.99916 |
| Buy USDE with USDC | 49.84 USDE | 0.99989 | 1.0000 |
| Buy HYPE with USDE | 0.58 HYPE | 85.902 | 85.919 |
| Sell HYPE for USDC, retaining one test lot | 0.57 HYPE | 86.014 | 85.997 |
| Immediate HYPE cleanup | 0.01 HYPE | 86.015 | 85.585 |
| Immediate USDE cleanup | 0.01 USDE | 0.9996 | 0.99461 |

Both cleanup orders were independently confirmed by `orderStatus` as filled `FrontendMarket` orders with `reduceOnly=false`. Their notionals were **0.86015 USDC** and **0.009996 USDC**, demonstrating the actual bot's sub-$10 path without widening its limits. The second triangle deliberately retained exactly one additional HYPE lot for this test; no extra purchase or holding pause was introduced. First-to-last exchange fill intervals were **2.314 seconds** for triangle A and **5.814 seconds** for triangle B including cleanup. The deliberate whole HYPE lot was sold **2.167 seconds** after the preceding closing fill. These are observed exposure intervals, not venue latency guarantees.

The fresh starting baseline was **71.00072733 USDC**, **0.00880303 HYPE**, **0.00474002 USDE** and **0.00105553 USDT0**, with total indicative opening equity **71.7637745656681 USDC**. It reflects the user's intervening account activity; the old journal was not rewritten. Final cash was **70.95442902 USDC**, a **−0.04629831 USDC** cash change. Final residuals were:

| Token | Confirmed quantity | Lot size | Fresh indicative USDC |
|---|---:|---:|---:|
| HYPE | 0.00799105 | 0.01 | 0.687350165750 |
| USDE | 0.00460243 | 0.01 | 0.004600589028 |
| USDT0 | 0.00758451 | 0.01 | 0.007579655914 |

Every residual is below one lot; **no whole-lot exposure remains**. Total residual value was **0.6995304106916 USDC**, with bid marks about 388 ms old. Opening-to-ending cash-plus-marked-inventory change was **−0.1098151349765 USDC**. This includes changes in pre-existing inventory marks; it is not realized cash P&L. The forced tests demonstrate execution and cleanup, not profitable arbitrage. Fees were **0.00081198 HYPE**, **0.03493102 USDT0**, **0.00697759 USDE**, and **0.04189901 USDC**, preserving actual fee tokens.

The independent Decimal audit consumed **10 raw WebSocket/REST fills**, reconstructed every token balance, checked lots and fixed limits, and matched the independently queried final account to atomic precision. The observer tape `market/run-1790782575779641033` verified exactly. Compact evidence is in `review/2026-09-30-residual-fix/independent-ledger.json`; raw recordings remain under the live session. Release validation passed **71 checks**, including recorded-fill sizing, opening-inventory profit correction, missing marks, coarser lot rules, cleanup encoding/minimum isolation, writer failure, partial/lost-ack recovery, and the unchanged hot allocation test. Historical recordings of formats **1–4** verified.

| Measurement | p50 | p99 |
|---|---:|---:|
| Receipt → detector decision, 1,547 frames | 0.445 ms | 2.428 ms |
| Queue age | 0.417 ms | 2.112 ms |
| Submission → HTTP response, 8 orders | 964.242 ms | 1,105.192 ms |
| Prepared order → terminal fill/balance confirmation, 8 orders | 1,157.576 ms | 1,403.378 ms |
| Execution journal durable write, 70 records | 3.264 ms | 41.974 ms |

Quota was **1 CPU**, `100000 100000`. Cgroup counters measured **0.591924 CPU seconds over 22.973869 wall seconds**, about **2.58% of one core** after the execution journal opened. A separate startup sample was 18.02% with 5.547 MiB memory; it is not a steady-state average. Session recordings occupied **6,973,232 bytes**. No artificial execution delays or paper deadline samples were introduced. The dedicated continuous paper container and its accounts were not restarted or changed by this retest.

## Paper model 5: sizing and continuous cleanup (30 September 2026 UTC)

Model 5 shares the pure lot-aware planner with live accounting version 2, adds private-shadow estimates and directly sells confirmed whole-lot residuals. A cleanup order may deliberately use a smaller observable chunk. Submitted quantities and limits remain fixed; confirmation is still required before proceeds can be used. Persistent waiting/retry state distinguishes temporary liquidity limits from unknown fills. The default image still rejects live commands; no real orders or credentials were used during this change.

Docker release checks passed **59 checks in the default build** and **78 with the optional live feature**, including the public probe check. New cases cover exact migration cash/token conservation, sub-$10 cleanup, 250/500-ms boundaries, post-arrival quote exclusion, shadow-private estimates, opening-inventory profit adjustment, repeated snapshots, retry-state persistence, coarse lots, missing marks and unresolved cleanup. The existing hot/reference replay check now includes format 5. Saved formats 1–4 verified using `runs/smoke-final/run-1790622687314035991`, `runs/fast-depth-replay-check`, `runs/run-1790631216054513033` and `runs/format4-smoke/run-1790722781878884572`. Their original accounting remains unchanged.

The unchanged hot allocation test ran through the 1-CPU service image: **zero allocations over 200,000 updates**, 210 routes and 29 markets. Two compiled feature variants both measured p50 **401 ns**, with p99 **1,123 / 1,423 ns**; effective quota was `100000 100000`. These are numeric-kernel microbenchmarks, separate from receiver/queue/Decimal processing.

**Historical comparison:** `runs/model5-validation/failure-window/` contains 8,090 original records from monotonic 46,780–46,860 seconds of `runs/run-1790736569099900517`, surrounding the **15:49 UTC** failures. It adds one explicitly synthetic Open for warm-up and otherwise preserves original receipt, processing and completion clocks. Both comparisons start independent accounts; neither changes the real recording or running accounts. Model 4 reproduces the three recorded balances and pauses exactly. The final model-5 counterfactual gives:

| Each-way delay | Completed / failed closed attempts | Cash change from closed attempts | Inventory-adjusted closed profit | Remaining limitation |
|---|---:|---:|---:|---|
| 100 ms | 2 / 2 | +0.92637798 USDC | +0.852714537400 USDC | Next HYPE sell unobservable; reservation/exposure retained |
| 250 ms | 10 / 18 | +18.64344486 USDC | +18.140119848460 USDC | Account available, only sub-lot residuals |
| 500 ms | 2 / 2 | +1.51397031 USDC | +1.440294897400 USDC | Next HYPE sell unobservable; reservation/exposure retained |

The primary account's final cash is **10,018.64344486 USDC**, with 0.006639 HYPE, 0.0091300 USDE and 0.0070772 USDT0. These revised outcomes are **counterfactual**, with additional simulated timer dispatch delay assumed zero and observed input-processing delays preserved. They demonstrate continued cleanup/execution in the model; they do not establish venue execution or arbitrage profitability. The two unknown outcomes demonstrate the remaining limitation of sparse public depth rather than a recoverable dust pause.

The eight saved real orders from `review/2026-09-30-residual-fix/independent-ledger.json` were recalculated using model fees and atomic round-up. Modeled fees exceed the observed totals by **one atomic unit per order**, except the three-fill USDT0 sell, which differs by **two units**. Results are in `runs/model5-validation/actual-fee-comparison.json`. Aggregation and per-fill rounding differ; this small sample does not establish a universal venue rule.

The bounded fast-only calibration mode ran locally for 30 seconds at **1 CPU**: 56 depth snapshots, median receipt gap **538.375 ms**, receipt-to-parse p50/p99 **13.044/79.357 μs**, and two application-ping RTTs of **241.571/282.173 ms**. It records reconnects and effective quota. This validates the probe, **not Tokyo timing**; `deployment_region` is null. The calibration command in the README is prepared for a future `ap-northeast-1` host. The latency grid remains 100/250/500 ms each way; public RTT cannot substitute for committed-order confirmation latency.

**Final public smoke:** `runs/model5-smoke-final/run-1790805197145583230`, a 600-second run with public connections from **21:53:17.716 to 22:03:17.014 UTC**. The controlled reconnect produced a **1.517-second** Close-to-Open gap. The durable terminal checkpoint and exact replay passed, including replay with the final deployment binary. It recorded **37,016 frames**, no malformed books and **26,829,479 journal bytes** (25.59 MiB). No positive episodes or entries occurred; the three separate smoke accounts stayed at 10,000 USDC. There are no execution-timer samples in this quiet run.

| Smoke measurement | p50 | p99 |
|---|---:|---:|
| Receipt → decision | 0.801 ms | 2.961 ms |
| Queue age | 0.768 ms | 2.910 ms |

There were 210 structural routes, 180 dormant, and 30 with prices. Including startup and reconnect time, those 30 had **98.11% fresh-price coverage** and **80.48% full-L2 traded-side coverage**. BBO-only availability is not included in the latter. CPU counters measured **8.638551 CPU seconds over 586.83 wall seconds**, or **1.47% of one core**, with quota `100000 100000`; sampled memory was 8.94 MiB. These measurements include concurrent local validation work and do not predict Tokyo latency.

**Cutover and actual simulated cleanup:** model-4 `runs/run-1790736569099900517` ended cleanly at **22:04:23.426 UTC**, terminal sequence **6,319,385**. The checkpoint matched its manifest and durable terminal record. Startup exposed two unbuffered JSON reads on the Windows bind mount; replacing them with the standard buffered reader removed the delay. No current pointer or account was changed during that stalled startup. The resulting recording gap, ending at **22:07:41.424 UTC**, is excluded from healthy coverage.

Model-5 `runs/run-1790806059942522210` continues the **same `bbo-ioc-v4-2026-09-30` funding epoch**. An independent comparison verified unchanged opening balances, cumulative counters, historical cash, reservations and shadow depletion, with **zero added funding**. A fixed prefix through **22:08:34.892 UTC** verified exactly. A separate Decimal audit reconstructed all **five confirmed cleanup fills**, checked quantities, fees, limits and arrival/confirmation causality, and matched every final token balance. All three accounts resumed availability, with no pending/unknown orders or whole-lot inventory:

| Each-way delay | Available USDC | HYPE residual | USDE residual | Inherited-inventory recovery proceeds |
|---|---:|---:|---:|---:|
| 100 ms | 10,001.30894260 | 0.001936 | 0.0055480 | 3.72291230 USDC |
| 250 ms | 10,043.36592563 | 0.001957 | 0.0032540 | 1,043.17003963 USDC |
| 500 ms | 9,997.02249411 | 0.001936 | 0.00656435 | 2.72344225 USDC |

Both token lots are **0.01**. Fresh residual marks were **0.18147209 / 0.18108728 / 0.18248805 USDC**, respectively, about 127 ms old. All model-5 closed-cycle profit and counter deltas were **zero** in this prefix. The recovered capital includes market movement while model 4 retained inventory; it is not model-5 arbitrage profit. Cumulative old outcomes remain intact. The 10 cleanup deadline samples had p50/p99 dispatch lag **0.793/1.794 ms**. A separate post-start window used **1.029285 CPU seconds over 65.49 seconds** (1.57% of one core); sampled memory was 11.11 MiB. The prefix contains 2,412,932 journal bytes. The public screener remains running with the default unsigned build, 1 CPU and no real orders.

Execution smoke image: `sha256:920f7150db77da5e8a4cfbb3095234f876e63cca2a86b170f5487ff7cca9ac2b`. Deployment image after the buffered-startup fix: `sha256:3acebb70f49fdfe729c460fd0e0c0e922727c4f97b3762c0d4b51af0e1bd3055`. At cutover, deployed source hashes matched the tested checkout. Raw comparison, fee, CPU, migration and replay artifacts are under `runs/model5-validation/`; compact results are in `review/2026-09-30-paper-model5/validation.json`. The daily review now distinguishes automatic known-inventory cleanup from unresolved execution and keeps model periods and scenarios separate.
