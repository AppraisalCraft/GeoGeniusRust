//! SQL text whose prepared statement is kept for the next time.
//!
//! `diesel::sql_query` prepares its statement on every call, because it cannot know whether the
//! text will come again. For a statement that runs once for each row, parsing takes longer than
//! running it.

use diesel::prelude::*;
use diesel::query_builder::{AstPass, Query, QueryFragment, QueryId};
use diesel::query_dsl::RunQueryDsl;
use diesel::serialize::ToSql;
use diesel::sql_types::{HasSqlType, Untyped};
use diesel::sqlite::Sqlite;
use std::marker::PhantomData;

/// Like `diesel::sql_query`, for text that is the same each time. Every `?` in it is a value to
/// bind, also within quotes.
pub(crate) fn cached_sql(sql: &'static str) -> CachedSql {
    let (text, rest) = split(sql);
    CachedSql { text, rest }
}

/// The text before the next value, and what follows the value if there is one.
fn split(sql: &'static str) -> (&'static str, Option<&'static str>) {
    match sql.split_once('?') {
        Some((text, rest)) => (text, Some(rest)),
        None => (sql, None),
    }
}

pub(crate) struct CachedSql {
    text: &'static str,
    rest: Option<&'static str>,
}

/// A query, a value, and the text up to the next value.
pub(crate) struct Bound<Q, V, ST> {
    query: Q,
    value: V,
    text: &'static str,
    rest: Option<&'static str>,
    sql_type: PhantomData<ST>,
}

fn bound<Q, V, ST>(query: Q, rest: Option<&'static str>, value: V) -> Bound<Q, V, ST> {
    let (text, rest) = split(rest.expect("a `?` for each value"));
    Bound {
        query,
        value,
        text,
        rest,
        sql_type: PhantomData,
    }
}

impl CachedSql {
    pub(crate) fn bind<ST, V>(self, value: V) -> Bound<Self, V, ST> {
        let rest = self.rest;
        bound(self, rest, value)
    }
}

impl<Q, V, ST> Bound<Q, V, ST> {
    pub(crate) fn bind<ST2, V2>(self, value: V2) -> Bound<Self, V2, ST2> {
        let rest = self.rest;
        bound(self, rest, value)
    }
}

impl QueryFragment<Sqlite> for CachedSql {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        out.push_sql(self.text);
        Ok(())
    }
}

impl<Q, V, ST> QueryFragment<Sqlite> for Bound<Q, V, ST>
where
    Sqlite: HasSqlType<ST>,
    Q: QueryFragment<Sqlite>,
    V: ToSql<ST, Sqlite>,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
        self.query.walk_ast(out.reborrow())?;
        out.push_bind_param::<ST, V>(&self.value)?;
        out.push_sql(self.text);
        Ok(())
    }
}

// Without an id of its own, a query is known to the cache by its text.
impl QueryId for CachedSql {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<Q, V, ST> QueryId for Bound<Q, V, ST> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl Query for CachedSql {
    type SqlType = Untyped;
}

impl<Q, V, ST> Query for Bound<Q, V, ST> {
    type SqlType = Untyped;
}

impl RunQueryDsl<SqliteConnection> for CachedSql {}
impl<Q, V, ST> RunQueryDsl<SqliteConnection> for Bound<Q, V, ST> {}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::{InstrumentationEvent, SimpleConnection};
    use diesel::sql_types::{BigInt, Nullable, Text};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }

    #[test]
    fn values_are_new_each_time_and_the_statement_is_prepared_once() {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        conn.batch_execute("CREATE TABLE t (a INTEGER, b TEXT)")
            .unwrap();
        let kept = Arc::new(AtomicUsize::new(0));
        let count = kept.clone();
        conn.set_instrumentation(move |event: InstrumentationEvent<'_>| {
            if let InstrumentationEvent::CacheQuery { .. } = event {
                count.fetch_add(1, Ordering::Relaxed);
            }
        });
        for a in 0..3 {
            cached_sql("INSERT INTO t (a, b) VALUES (?, ?)")
                .bind::<BigInt, _>(a)
                .bind::<Nullable<Text>, _>((a > 0).then_some("x"))
                .execute(&mut conn)
                .unwrap();
        }
        let sum: Row = cached_sql("SELECT sum(a) AS v FROM t WHERE b = ? AND a < ?")
            .bind::<Text, _>("x")
            .bind::<BigInt, _>(9)
            .get_result(&mut conn)
            .unwrap();
        assert_eq!(sum.v, 3);
        // One for each of the two texts.
        assert_eq!(kept.load(Ordering::Relaxed), 2);
    }

    #[test]
    #[should_panic(expected = "a `?` for each value")]
    fn a_value_without_a_place_is_a_mistake() {
        let _ = cached_sql("SELECT 1").bind::<BigInt, _>(1);
    }
}
