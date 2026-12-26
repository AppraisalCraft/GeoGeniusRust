#[path = "../../join.rs"]
mod join;

fn main() {
    join::run(
        "PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA journal_mode = WAL;",
    );
}
