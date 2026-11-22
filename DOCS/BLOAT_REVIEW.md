# Code bloat review and fix plan

**Implemented and verified locally on 22 November 2026.** Docker release tests passed with default features (67) and all features (86). The candidate reproduced the full pre-change reports on all three tapes below. Each of the six replay overrides was rejected during exact verification and on the observer tape. A paper replay with a 175 ms arrival assumption produced one independently funded account and was labeled counterfactual. [Malformed-frame recording and replay test](../tests/research.rs#L532)

The findings and fix plan below describe the review of commit `7de6a76`.

### 1. Make raw-frame recording tolerate a failed decode

The engine already handles an unreadable frame by invalidating the affected books and recording an `invalid_frame` event. In formats 6–10 the journal parses the frame again to find an optional hub reference. A JSON syntax error at that point terminates the writer before it records the frame or the engine's decision. In a disposable check using the real `Journal`, format 10 wrote a valid control frame. For the same incomplete frame, format 5 wrote a record and format 10 failed with zero event bytes. [Engine frame handling](../src/engine.rs#L406) · [Journal encoding](../src/journal.rs#L57)

Make hub-reference extraction optional for raw text. Keep the original frame on decode failure and keep archive lookup errors visible for genuine references. Extend the existing journal round-trip check with one incomplete frame followed by a valid frame. Check that both records survive, replay reproduces the invalidation, and the existing hub-reference case still restores the original clocks and text. [Existing journal checks](../src/journal.rs#L137)

### 2. Calculate route depth once under the selected model

`Engine::evaluate` calculates the legacy depth deadline and observability, then overwrites both for every model from 4 onward. The modern branch also collects leg views into a vector just to compute a minimum deadline and check whether all legs have full L2 depth. The model-9 recording below exercised this branch 164,980 times. [Route evaluation](../src/engine.rs#L793)

Put the legacy calculation in its own branch. In the modern branch, walk the legs once and retain the earliest expiry and the full-depth flag. Preserve the current deadline fallback when a leg has no usable view and the distinction between top-only, empty, and full-depth observations. Run the existing depth-expiry and reactivation check, then compare route coverage and episode events on the same recordings. [Depth coverage test](../tests/research.rs#L857)

### 3. Give replay options one definition

Four public functions forward progressively longer argument lists into `replay_timing`. The final signature takes eight arguments, and the CLI and journal each enumerate the options that make a replay counterfactual. That creates two places to update whenever a research assumption is added. [Replay functions](../src/journal.rs#L500) · [CLI report labeling](../src/main.rs#L126)

Use one options value with named fields and one predicate for changed assumptions. Keep the short recorded-replay call used by recovery. Migrate the CLI and in-repository callers, checking downstream use before removing public names. Verify that overrides still reject exact verification, start independent paper accounts, and label the output as counterfactual. Observer-only recordings must still reject overrides. [Recovery caller](../src/journal.rs#L798) · [Replay checks](../tests/research.rs#L653)

### Baseline and stopping point

Docker release tests passed with both configurations, 66 with default features and 85 with all features. The following saved tapes passed `replay --verify` using an image whose Rust source and Cargo manifest and lockfile matched the checkout.

| Tape under `runs/` | Frames | Coverage |
|---|---:|---|
| `smoke-final/run-1790622687314035991` | 13,825 | Format 1, three paper accounts |
| `live/spot-residual-20260930-153531/market/run-1790782575779641033` | 1,547 | Observer tape, zero paper accounts |
| `local-calibration-nov22/public-smoke/run-1795306168869792731` | 4,987 | Model 9, 4,925 accepted books, 210 routes. Final accounts and coverage matched the saved report. |

The model-9 tape had zero positive episodes. Pair it with the existing fill, conservation, and delayed-entry tests when checking account behavior. Keep the independent route cross-check, historical replay models, and bounded live reconciliation. The 11.55 MB reference PDF accounts for 81% of tracked file bytes and is excluded from the Docker build context.

The normalizer and cold engine also decode the same market frame. Sharing a decoded update would change what travels through the queue and where its availability clock is assigned. Defer that change until a fixed-input profile shows enough benefit. Measure fresh CPU or elapsed time across the whole replay because its reported decision timings come from the recording. [Normalizer](../src/hot.rs#L192) · [Book clocks](../src/book.rs#L16) · [Replay timing](../src/journal.rs#L634)
