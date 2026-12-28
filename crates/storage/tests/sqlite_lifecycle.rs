use blockcell_storage::{knowledge_index::KnowledgeIndex, memory::MemoryStore};
use rusqlite::Connection;
use tempfile::tempdir;

fn table_exists(db: &Connection, name: &str) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn future_knowledge_schema_is_not_downgraded() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("knowledge.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA user_version=99").unwrap();
    assert!(KnowledgeIndex::open(&path).is_err());
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        99
    );
    assert!(!table_exists(&db, "knowledge_entries"));
}

#[test]
fn failed_knowledge_migration_restores_previous_fts() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("knowledge.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE knowledge_fts(value TEXT); INSERT INTO knowledge_fts VALUES ('original'); CREATE TABLE knowledge_entries(id TEXT);").unwrap();
    assert!(KnowledgeIndex::open(&path).is_err());
    assert_eq!(
        db.query_row("SELECT value FROM knowledge_fts", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "original"
    );
}

#[test]
fn failed_memory_migration_rolls_back_new_tables() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("memory.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE memory_meta(invalid TEXT)")
        .unwrap();
    assert!(MemoryStore::open(&path).is_err());
    assert!(!table_exists(&db, "memory_items"));
}

#[test]
fn missing_current_fts_is_rebuilt_from_entries() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("knowledge.db");
    drop(KnowledgeIndex::open(&path).unwrap());
    let db = Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO knowledge_entries VALUES ('id','file','anchor','sentinel','hash','scope','source','time',NULL); DROP TABLE knowledge_fts;").unwrap();
    drop(KnowledgeIndex::open(&path).unwrap());
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM knowledge_fts WHERE knowledge_fts MATCH 'sentinel'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn concurrent_first_open_serializes_migrations() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("memory.db");
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                barrier.wait();
                MemoryStore::open(&path).unwrap();
            });
        }
    });
}
