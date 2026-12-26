use diesel::prelude::*;

fn main() {
    let mut conn = SqliteConnection::establish(":memory:").expect("open :memory:");
    diesel::sql_query(
        "CREATE TABLE property (id INTEGER PRIMARY KEY, lon DOUBLE NOT NULL, lat DOUBLE NOT NULL, zip TEXT)",
    )
    .execute(&mut conn)
    .expect("create property");
    let version = geogenius::sqlite_version(&mut conn).expect("sqlite_version");
    println!("{version}");
}
