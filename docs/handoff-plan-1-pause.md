# Plan 1 pause handoff

Plan 1 is paused. Plans 2–4 have not been started.

## Branch and pull request

- Branch: `plan-1-foundation`
- Task 11 commit: `774e8dd7a4a5391e2d0dabc1fbff04cbc7e0b3cd`
- Handoff commit: `5f4704f45334715bc30a661a210b493e0a1a14c1`
- Branch tip when these hashes were written: `24e27a0fc06a3839ab1cd1218aec78c3b4265f88`
- Draft pull request: https://github.com/AppraisalCraft/GeoGeniusRust/pull/1
- The pull request is a draft. Do not mark it ready from this pause.

## Done

Tasks 1–10 are committed. Their plan checkboxes are ticked, except Task 3 Step 5.

Task 11 Steps 1–3 are ticked. The relation engine, synthetic national generator, and `tests/relate.rs` are on the branch. On the pause machine, `cargo test -p geogenius --features test-support --test relate` passed 10 tests, and clippy `-D warnings` plus `cargo fmt --check` passed.

## Unfinished

- Task 11 Step 4 is open. The full-scale measurement did not finish.
- Task 11 Step 5 is open. The implementation is committed; the measurement checkpoint is not complete.
- Nothing from this pause is left uncommitted. The brief is on `plan-1-foundation`.
- Task 3 Step 5 is open.

## Open owner steps

- Task 3 Step 5: record PostGIS tier B. It was not recorded. The pause environment had no PostGIS and no Docker, and neither was installed. Nothing else in plan 1 depends on this step. Until tier B is recorded and green, claim agreement with tier A only.

## Platforms

Windows and macOS are not yet confirmed on Windows/macOS. No green CI run has been recorded for those targets.

## Measurements and misses

Details are in `docs/measurements.md`.

The full-scale `national(1.0, 1)` run was stopped during setup, before the timed rebuild. The benchmark printed no setup time, rebuild wall time, thread count, or `RelateStats` fields.

- Stopped after 1:16:17 of wall time, still preparing boundaries.
- Peak resident memory of the benchmark executable during that setup: 548776 KiB.
- Timed rebuild wall time: not measured.
- Every `RelateStats` field: not measured.
- Overlay time share: not measured.

Miss: the full-scale Task 11 measurement was not obtained. This is not a completed-run miss against 48 minutes or 4 GB, because the timed rebuild never started. The setup-only peak is under 4 GB and is not the rebuild peak. No smaller scale was run after the stop. The full-scale run stays open.

Earlier local measurements for Tasks 1–10, including their misses, remain in `docs/measurements.md`.

## Resume on a Mac

- Install Rust 1.97.0 with rustup and use that toolchain.
- Docker is not required.
- Do not install PostGIS or Docker for the resume. Task 3 Step 5 stays an owner step.
- Check out `plan-1-foundation`.
- Confirm `cargo test -p geogenius --features test-support --test relate`.

## Exact next step

Finish Task 11 Step 4 on the Mac. Build the relate benchmark, then run the benchmark executable itself, not `cargo`, under a peak-memory timer. It must time one rebuild of a prebuilt `national(1.0, 1)`. Record machine, threads, setup time, rebuild wall time, peak resident memory, and every `RelateStats` field in `docs/measurements.md`. Report a miss if rebuild wall time exceeds 48 minutes or peak resident memory exceeds 4 GB, and include the overlay time share on a miss. Do not add a speed-up without the owner's go-ahead. If the Mac cannot finish scale 1, run the largest scale it can, record that scale, and leave the full-scale run open.

Do not start plans 2–4.
