# Measurements

Machine for every local number below, unless a later section names another:

- CPU: Intel(R) Xeon(R) Processor, 4 cores, 4 threads
- Memory: 15 GiB
- OS: Ubuntu 24.04.5 LTS, Linux 6.12.120 x86_64

## Task 1

Local checks on this machine, Rust 1.97.0:

| Check | Result |
|---|---|
| `cargo test -p geogenius` | pass (5 URI unit tests, 9 capability tests) |
| `cargo test -p geogenius --no-default-features` against system SQLite | pass; system SQLite 3.45.1 |
| `cargo build -p geogenius --no-default-features` | pass |
| host-a `cargo run` / `cargo test` | pass; printed SQLite 3.53.2; one `libsqlite3-sys` 0.38.2; Diesel 2.4.1 |
| host-b `cargo run` / `cargo test` | pass; printed SQLite 3.53.2; one `libsqlite3-sys` 0.38.2; Diesel 2.4.0 |
| `fallible_nullable_custom_function_in_rtree_join` on Diesel 2.4.1 and 2.4.0 | pass on both |
| `schema_qualified_table_macro_reads_attached_db` on Diesel 2.4.1 and 2.4.0 | pass on both |
| workspace resolution of `libsqlite3-sys` | 0.40.0 (inside `>=0.38.2, <0.41`) |
| `cargo test -p geogenius --target x86_64-unknown-linux-musl` | pass |
| `cargo build -p geogenius --no-default-features --target wasm32-unknown-unknown` | pass locally |
| `cargo fmt --check` and clippy `-D warnings` | pass |

Windows and macOS: not yet confirmed on Windows/macOS. The `windows_drive_path` and `verbatim_drive_path` tests have not run here.

`detach_fails_inside_a_transaction_that_read_the_database`: `DETACH` failed while the transaction that had read `geo.area` was open, and succeeded after `COMMIT`.
