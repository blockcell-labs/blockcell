use blockcell_core::{token_usage::Record, Error, Paths, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

fn failure(error: rusqlite::Error) -> Error {
    Error::Storage(format!("Token usage: {error}"))
}

fn open(paths: &Paths, agent: &str) -> Result<Connection> {
    let path = paths.for_agent(agent).base.join("token-usage.sqlite3");
    crate::sqlite::open(&path, "token usage", |connection| {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS calls (
            at INTEGER NOT NULL, turn TEXT NOT NULL, source TEXT NOT NULL, session TEXT,
            provider TEXT NOT NULL, model TEXT NOT NULL, total INTEGER,
            input INTEGER, output INTEGER, cache_read INTEGER, cache_write INTEGER
        ); CREATE INDEX IF NOT EXISTS calls_at ON calls(at);
        CREATE INDEX IF NOT EXISTS calls_session_at ON calls(session,at) WHERE session IS NOT NULL;",
            )
            .map_err(failure)
    })
}

#[derive(Serialize)]
pub struct SessionUsage {
    calls: u64,
    subagent_calls: u64,
    reported: u64,
    total: Option<u64>,
    input: Option<u64>,
    output: Option<u64>,
    cache_input: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
    last_input: Option<u64>,
}

pub fn session_usage(paths: &Paths, agent: &str, session: &str) -> Result<SessionUsage> {
    open(paths, agent)?
        .query_row(
            "SELECT count(*), count(*) FILTER (WHERE source='subagent'), count(total),
                    sum(total), sum(input), sum(output),
                    sum(input) FILTER (WHERE cache_read BETWEEN 0 AND input),
                    sum(cache_read) FILTER (WHERE cache_read BETWEEN 0 AND input), sum(cache_write),
                    (SELECT input FROM calls WHERE session=?1 AND source IN ('chat','project')
                     ORDER BY at DESC, rowid DESC LIMIT 1)
             FROM calls WHERE session=?1",
            [session],
            |row| {
                Ok(SessionUsage {
                    calls: row.get(0)?,
                    subagent_calls: row.get(1)?,
                    reported: row.get(2)?,
                    total: row.get(3)?,
                    input: row.get(4)?,
                    output: row.get(5)?,
                    cache_input: row.get(6)?,
                    cache_read: row.get(7)?,
                    cache_write: row.get(8)?,
                    last_input: row.get(9)?,
                })
            },
        )
        .map_err(failure)
}

pub fn append(paths: &Paths, record: &Record) -> Result<()> {
    let tokens = &record.tokens;
    open(paths, &record.agent)?.execute(
        "INSERT INTO calls(at,turn,source,session,provider,model,total,input,output,cache_read,cache_write)
         VALUES(?,?,?,?,?,?,?,?,?,?,?)",
        params![record.at, record.turn, record.source, record.session, record.provider, record.model,
            tokens.total, tokens.input, tokens.output, tokens.cache_read, tokens.cache_write],
    ).map_err(failure)?;
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Query {
    pub agent: Option<String>,
    pub days: u32,
    pub model: Option<String>,
    pub period: Option<String>,
    pub recent: bool,
    pub offset: u32,
}

#[derive(Serialize)]
pub struct Report {
    pub buckets: Vec<Bucket>,
    pub rows: Vec<Detail>,
    pub more: bool,
}

#[derive(Serialize)]
pub struct Bucket {
    period: String,
    model: String,
    calls: u64,
    reported: u64,
    total: Option<u64>,
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
}

#[derive(Serialize)]
pub struct Detail {
    session: Option<String>,
    turn: String,
    source: String,
    provider: String,
    model: String,
    at: i64,
    calls: u64,
    reported: u64,
    total: Option<u64>,
}

pub fn report_for(paths: &Paths, agent: &str, query: &Query) -> Result<Report> {
    let mut connection = open(paths, agent)?;
    let transaction = connection.transaction().map_err(failure)?;
    let period = if query.days == 1 {
        "CAST(CAST(strftime('%H', at/1000, 'unixepoch','localtime') AS INTEGER)/3 AS TEXT)"
    } else {
        "date(at/1000, 'unixepoch','localtime')"
    };
    let since = if query.days == 0 {
        0
    } else {
        transaction
            .query_row(
                "SELECT unixepoch('now','localtime','start of day',?,'utc')*1000",
                [format!("-{} days", query.days - 1)],
                |row| row.get::<_, i64>(0),
            )
            .map_err(failure)?
    };
    let mut summary = transaction
        .prepare(&format!(
            "SELECT {period} AS bucket,model,count(*),count(total),sum(total),
                sum(input),sum(output),sum(cache_read),sum(cache_write)
         FROM calls WHERE at>=? GROUP BY bucket,model ORDER BY bucket"
        ))
        .map_err(failure)?;
    let buckets = summary
        .query_map([since], |row| {
            Ok(Bucket {
                period: row.get(0)?,
                model: row.get(1)?,
                calls: row.get(2)?,
                reported: row.get(3)?,
                total: row.get(4)?,
                input: row.get(5)?,
                output: row.get(6)?,
                cache_read: row.get(7)?,
                cache_write: row.get(8)?,
            })
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    let order = if query.recent {
        "max(at) DESC"
    } else {
        "sum(total) DESC, max(at) DESC"
    };
    let mut details = transaction
        .prepare(&format!(
            "SELECT turn,source,provider,model,max(at),count(*),count(total),sum(total),session
        FROM calls WHERE at>=?1 AND (?2 IS NULL OR model=?2) AND (?3 IS NULL OR {period}=?3)
        GROUP BY turn,source,provider,model ORDER BY {order},turn,provider,model LIMIT 6 OFFSET ?4"
        ))
        .map_err(failure)?;
    let mut rows = details
        .query_map(
            params![since, query.model, query.period, query.offset],
            |row| {
                Ok(Detail {
                    turn: row.get(0)?,
                    source: row.get(1)?,
                    provider: row.get(2)?,
                    model: row.get(3)?,
                    at: row.get(4)?,
                    calls: row.get(5)?,
                    reported: row.get(6)?,
                    total: row.get(7)?,
                    session: row.get(8)?,
                })
            },
        )
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    let more = rows.len() > 5;
    rows.truncate(5);
    Ok(Report {
        buckets,
        rows,
        more,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_usage_pairs_cache_counts_and_isolates_sessions() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(temp.path().canonicalize().unwrap());
        let mut record = Record::begin("work", "test", "demo");
        record.session = Some("sid~ws_one".into());
        record.source = "chat";
        record.tokens = blockcell_core::token_usage::Tokens::parse(
            &serde_json::json!({"input_tokens":50,"output_tokens":20,"cache_read_input_tokens":40,"cache_creation_input_tokens":10}),
            true,
        );
        append(&paths, &record).unwrap();
        record.source = "subagent";
        record.tokens.cache_read = None;
        append(&paths, &record).unwrap();
        record.session = Some("sid~ws_two".into());
        append(&paths, &record).unwrap();
        record.session = None;
        append(&paths, &record).unwrap();
        let stats = session_usage(&paths, "work", "sid~ws_one").unwrap();
        assert_eq!(
            (stats.calls, stats.subagent_calls, stats.total),
            (2, 1, Some(240))
        );
        assert_eq!(
            (stats.input, stats.cache_input, stats.cache_read),
            (Some(200), Some(100), Some(40))
        );
        assert_eq!(
            session_usage(&paths, "default", "sid~ws_one")
                .unwrap()
                .total,
            None
        );
        assert_eq!(
            session_usage(&paths, "work", "sid~ws_two")
                .unwrap()
                .cache_input,
            None
        );
    }

    #[test]
    fn token_usage_filters_periods_and_pages_without_changing_summary() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(temp.path().canonicalize().unwrap());
        let now = chrono::Utc::now().timestamp_millis();
        for index in 0..7 {
            let mut record = Record::begin("default", "test", "demo");
            record.at = if index == 0 { now - 172800000 } else { now };
            record.tokens.total = Some(index);
            append(&paths, &record).unwrap();
        }
        let mut query = Query {
            days: 1,
            ..Default::default()
        };
        let first = report_for(&paths, "default", &query).unwrap();
        assert_eq!(first.buckets[0].total, Some(21));
        assert_eq!(first.rows[0].total, Some(6));
        assert!(first.more);
        query.period = Some(first.buckets[0].period.clone());
        query.offset = 5;
        let next = report_for(&paths, "default", &query).unwrap();
        assert_eq!(next.rows[0].total, Some(1));
        assert!(!next.more);
        query.days = 7;
        query.period = None;
        assert_eq!(
            report_for(&paths, "default", &query).unwrap().buckets.len(),
            2
        );
    }

    #[test]
    fn token_usage_groups_turns_and_separates_agents() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(temp.path().canonicalize().unwrap());
        let mut record = Record::begin("work", "test", "demo");
        record.at = chrono::Utc::now().timestamp_millis();
        for value in [Some(9), None, Some(5)] {
            record.tokens.total = value;
            append(&paths, &record).unwrap();
        }
        let query = Query::default();
        let report = report_for(&paths, "work", &query).unwrap();
        assert_eq!(report.buckets[0].total, Some(14));
        assert_eq!(report.buckets[0].reported, 2);
        assert_eq!(report.rows.len(), 1);
        assert_eq!(report.rows[0].calls, 3);
        assert!(report_for(&paths, "default", &query)
            .unwrap()
            .rows
            .is_empty());
        assert!(report_for(
            &paths,
            "work",
            &Query {
                model: Some("other".into()),
                ..query
            }
        )
        .unwrap()
        .rows
        .is_empty());
    }
}
