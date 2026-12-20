use rusqlite::{Connection, params};
use serde::Serialize;
use std::{path::Path, sync::Mutex};

const MAX_TEXT: usize = 24_000;
const MAX_FACT: usize = 800;
const MAX_EPISODES: i64 = 5_000;

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub id: i64,
    pub kind: String,
    pub content: String,
    pub reply: String,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub enabled: bool,
    pub entries: Vec<Entry>,
}

pub struct Memory {
    db: Mutex<Connection>,
}

type Result<T> = std::result::Result<T, String>;

fn database_error(_: rusqlite::Error) -> String {
    "ARK memory database operation failed.".into()
}

fn read_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        kind: row.get(1)?,
        content: row.get(2)?,
        reply: row.get(3)?,
        created_at: row.get(4)?,
    })
}

fn search_expression(query: &str) -> String {
    let mut terms = Vec::new();
    for term in query.split(|c: char| !c.is_alphanumeric()) {
        let term = term.to_lowercase();
        if term.chars().count() < 3
            || [
                "what", "where", "when", "which", "about", "have", "does", "that", "this", "with",
                "your", "remember", "please", "tell", "the", "and", "for", "you", "from", "was",
                "are", "can", "how",
            ]
            .contains(&term.as_str())
            || terms.contains(&term)
        {
            continue;
        }
        terms.push(term);
        if terms.len() == 24 {
            break;
        }
    }
    terms
        .into_iter()
        .map(|term| format!("\"{term}\""))
        .collect::<Vec<_>>()
        .join(" OR ")
}

fn asks_user_identity(query: &str) -> bool {
    let words = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let words = format!(" {words} ");
    [" who am i ", " who ami ", " who i am ", " my name "]
        .iter()
        .any(|phrase| words.contains(phrase))
}

impl Memory {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|_| "Could not create ARK memory directory.")?;
        }
        let db = Connection::open(path).map_err(database_error)?;
        db.busy_timeout(std::time::Duration::from_secs(3))
            .map_err(database_error)?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA secure_delete=ON;")
            .map_err(database_error)?;
        let version: i64 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(database_error)?;
        if version > 2 {
            return Err("ARK memory database requires a newer application version.".into());
        }
        db.execute_batch("
            BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS settings (id INTEGER PRIMARY KEY CHECK(id=1), enabled INTEGER NOT NULL CHECK(enabled IN (0,1)));
            INSERT OR IGNORE INTO settings VALUES (1,1);
            CREATE TABLE IF NOT EXISTS memories (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL CHECK(kind IN ('fact','episode')),
                content TEXT NOT NULL,
                reply TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
                UNIQUE(kind,content,reply)
            );
            CREATE VIRTUAL TABLE IF NOT EXISTS memory_search USING fts5(content, reply, content='memories', content_rowid='id', tokenize='porter unicode61');
            INSERT INTO memory_search(memory_search,rank) VALUES('secure-delete',1);
            CREATE TRIGGER IF NOT EXISTS memory_insert AFTER INSERT ON memories BEGIN
                INSERT INTO memory_search(rowid,content,reply) VALUES(new.id,new.content,new.reply);
            END;
            CREATE TRIGGER IF NOT EXISTS memory_delete AFTER DELETE ON memories BEGIN
                INSERT INTO memory_search(memory_search,rowid,content,reply) VALUES('delete',old.id,old.content,old.reply);
            END;
            CREATE TRIGGER IF NOT EXISTS memory_update AFTER UPDATE ON memories BEGIN
                INSERT INTO memory_search(memory_search,rowid,content,reply) VALUES('delete',old.id,old.content,old.reply);
                INSERT INTO memory_search(rowid,content,reply) VALUES(new.id,new.content,new.reply);
            END;
            CREATE TABLE IF NOT EXISTS internet_monitors (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                query TEXT NOT NULL UNIQUE,
                interval_minutes INTEGER NOT NULL CHECK(interval_minutes BETWEEN 15 AND 10080),
                next_check INTEGER NOT NULL DEFAULT 0,
                last_check INTEGER,
                last_change INTEGER,
                digest TEXT,
                status TEXT NOT NULL DEFAULT 'Scheduled',
                changes INTEGER NOT NULL DEFAULT 0
            );
            PRAGMA user_version=2;
            COMMIT;
        ").map_err(database_error)?;
        Ok(Self { db: Mutex::new(db) })
    }

    pub(crate) fn connection(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.db
            .lock()
            .map_err(|_| "ARK memory is unavailable.".into())
    }

    fn enabled(db: &Connection) -> rusqlite::Result<bool> {
        db.query_row("SELECT enabled FROM settings WHERE id=1", [], |row| {
            row.get(0)
        })
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.connection()?
            .execute("UPDATE settings SET enabled=? WHERE id=1", [enabled])
            .map_err(database_error)?;
        Ok(())
    }

    pub fn save_fact(&self, id: Option<i64>, content: &str) -> Result<()> {
        let content = content.trim();
        if content.is_empty() || content.len() > MAX_FACT {
            return Err(format!(
                "A remembered fact must contain 1â€“{MAX_FACT} UTF-8 bytes."
            ));
        }
        let db = self.connection()?;
        if let Some(id) = id {
            let changed = db.execute("UPDATE memories SET content=?, created_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=? AND kind='fact'", params![content,id]).map_err(database_error)?;
            if changed == 0 {
                return Err("Remembered fact no longer exists.".into());
            }
        } else {
            db.execute(
                "INSERT OR IGNORE INTO memories(kind,content) VALUES('fact',?)",
                [content],
            )
            .map_err(database_error)?;
        }
        Ok(())
    }

    pub fn forget(&self, id: i64) -> Result<()> {
        let db = self.connection()?;
        db.execute("DELETE FROM memories WHERE id=?", [id])
            .map_err(database_error)?;
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(database_error)?;
        Ok(())
    }

    pub fn clear(&self) -> Result<()> {
        let db = self.connection()?;
        db.execute("DELETE FROM memories", [])
            .map_err(database_error)?;
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(database_error)?;
        Ok(())
    }

    pub fn record(&self, user: &str, assistant: &str) -> Result<()> {
        if user.trim().is_empty()
            || assistant.trim().is_empty()
            || user.len() > MAX_TEXT
            || assistant.len() > MAX_TEXT
        {
            return Ok(());
        }
        let mut db = self.connection()?;
        let tx = db.transaction().map_err(database_error)?;
        if Self::enabled(&tx).map_err(database_error)? {
            let normalized = user.trim().to_ascii_lowercase();
            let explicit = ["remember that ", "remember: ", "please remember that "]
                .iter()
                .find_map(|prefix| {
                    normalized
                        .starts_with(prefix)
                        .then(|| user.trim()[prefix.len()..].trim())
                });
            if let Some(fact) = explicit.filter(|fact| !fact.is_empty() && fact.len() <= MAX_FACT) {
                tx.execute(
                    "INSERT OR IGNORE INTO memories(kind,content) VALUES('fact',?)",
                    [fact],
                )
                .map_err(database_error)?;
            } else {
                tx.execute(
                    "INSERT OR IGNORE INTO memories(kind,content,reply) VALUES('episode',?,?)",
                    params![user, assistant],
                )
                .map_err(database_error)?;
            }
            tx.execute("DELETE FROM memories WHERE kind='episode' AND id < COALESCE((SELECT id FROM memories WHERE kind='episode' ORDER BY id DESC LIMIT 1 OFFSET ?),0)", [MAX_EPISODES-1]).map_err(database_error)?;
        }
        tx.commit().map_err(database_error)?;
        Ok(())
    }

    pub fn snapshot(&self, query: &str, before: Option<i64>) -> Result<Snapshot> {
        let db = self.connection()?;
        let expression = search_expression(query);
        let before = before.unwrap_or(i64::MAX);
        let mut stmt = if query.trim().is_empty() {
            db.prepare("SELECT id,kind,content,reply,created_at FROM memories WHERE id < ?1 ORDER BY id DESC LIMIT 50")
        } else if expression.is_empty() {
            db.prepare("SELECT id,kind,content,reply,created_at FROM memories WHERE id < ?1 AND instr(lower(content || ' ' || reply),lower(?2)) > 0 ORDER BY id DESC LIMIT 50")
        } else {
            db.prepare("SELECT m.id,m.kind,m.content,m.reply,m.created_at FROM memory_search JOIN memories m ON m.id=memory_search.rowid WHERE m.id < ?1 AND memory_search MATCH ?2 ORDER BY m.id DESC LIMIT 50")
        }.map_err(database_error)?;
        let args = if query.trim().is_empty() {
            vec![rusqlite::types::Value::Integer(before)]
        } else {
            vec![
                before.into(),
                if expression.is_empty() {
                    query.to_owned().into()
                } else {
                    expression.into()
                },
            ]
        };
        let entries = stmt
            .query_map(rusqlite::params_from_iter(args), read_entry)
            .map_err(database_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(database_error)?;
        Ok(Snapshot {
            enabled: Self::enabled(&db).map_err(database_error)?,
            entries,
        })
    }

    // Bound the serialized prompt itself, including JSON escaping and metadata.
    pub fn recall(
        &self,
        query: &str,
        recent: &[crate::ollama::Message],
        budget: usize,
    ) -> Result<String> {
        let db = self.connection()?;
        if budget < 120 || !Self::enabled(&db).map_err(database_error)? {
            return Ok(String::new());
        }
        let expression = search_expression(query);
        let mut candidates = Vec::new();
        if asks_user_identity(query) {
            // Identity questions often share no searchable words with introductions.
            // Search user-authored content, including introductions stored as episodes.
            let mut stmt = db.prepare("SELECT m.id,m.kind,m.content,m.reply,m.created_at FROM memory_search JOIN memories m ON m.id=memory_search.rowid WHERE memory_search MATCH 'content: (\"my name is\" OR \"i am\" OR \"i m\" OR \"i go by\")' ORDER BY (m.kind='fact') DESC, m.id DESC LIMIT 12").map_err(database_error)?;
            candidates = stmt
                .query_map([], read_entry)
                .map_err(database_error)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(database_error)?;
        }
        if !expression.is_empty() {
            let mut stmt = db.prepare("SELECT m.id,m.kind,m.content,m.reply,m.created_at FROM memory_search JOIN memories m ON m.id=memory_search.rowid WHERE memory_search MATCH ? ORDER BY (m.kind='fact') DESC, bm25(memory_search, 3.0, 0.5), m.id DESC LIMIT 30").map_err(database_error)?;
            for row in stmt
                .query_map([expression], read_entry)
                .map_err(database_error)?
            {
                let row = row.map_err(database_error)?;
                if !candidates.iter().any(|entry| entry.id == row.id) {
                    candidates.push(row);
                }
            }
        }
        let mut stmt = db.prepare("SELECT id,kind,content,reply,created_at FROM memories WHERE kind='fact' ORDER BY id DESC LIMIT 12").map_err(database_error)?;
        for row in stmt.query_map([], read_entry).map_err(database_error)? {
            let row = row.map_err(database_error)?;
            if !candidates.iter().any(|entry| entry.id == row.id) {
                candidates.push(row);
            }
        }
        let query_lower = query.to_lowercase();
        if [
            "remember",
            "recall",
            "last time",
            "previous conversation",
            "know about me",
            "did we discuss",
        ]
        .iter()
        .any(|phrase| query_lower.contains(phrase))
        {
            let mut stmt = db.prepare("SELECT id,kind,content,reply,created_at FROM memories WHERE kind='episode' ORDER BY id DESC LIMIT 8").map_err(database_error)?;
            for row in stmt.query_map([], read_entry).map_err(database_error)? {
                let row = row.map_err(database_error)?;
                if !candidates.iter().any(|entry| entry.id == row.id) {
                    candidates.push(row);
                }
            }
        }
        let mut selected = Vec::new();
        for entry in candidates {
            if entry.kind == "episode"
                && recent
                    .iter()
                    .any(|message| message.content == entry.content)
            {
                continue;
            }
            let item = serde_json::json!({
                "kind": entry.kind,
                "date": entry.created_at,
                "user": entry.content.chars().take(if entry.kind == "fact" { MAX_FACT } else { 500 }).collect::<String>(),
                "prior_assistant": entry.reply.chars().take(180).collect::<String>(),
            });
            selected.push(item);
            if serde_json::to_string(&selected)
                .map_err(|_| "Memory serialization failed.")?
                .len()
                > budget
            {
                selected.pop();
            }
        }
        if selected.is_empty() {
            Ok(String::new())
        } else {
            serde_json::to_string(&selected).map_err(|_| "Memory serialization failed.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_memory_recall_edit_forget_and_pause() {
        let dir =
            std::env::temp_dir().join(format!("ark-memory-test-{}", getrandom::u64().unwrap()));
        let db = dir.join("memory.sqlite3");
        {
            let memory = Memory::open(&db).unwrap();
            memory
                .record("Remember that my project is Quartz.", "Understood.")
                .unwrap();
            memory
                .record("We discussed PostgreSQL migration.", "Use a transaction.")
                .unwrap();
            memory
                .record("We discussed PostgreSQL migration.", "Use a transaction.")
                .unwrap();
            assert_eq!(memory.snapshot("", None).unwrap().entries.len(), 2);
        }
        {
            let memory = Memory::open(&db).unwrap();
            let recalled = memory.recall("What is my project?", &[], 900).unwrap();
            assert!(recalled.contains("Quartz"));
            let recalled = memory.recall("PostgreSQL migration", &[], 900).unwrap();
            assert!(recalled.contains("Use a transaction"));
            assert!(memory.recall("PostgreSQL", &[], 120).unwrap().len() <= 120);
            let fact = memory.snapshot("Quartz", None).unwrap().entries.remove(0);
            memory
                .save_fact(Some(fact.id), "My project is Topaz.")
                .unwrap();
            assert!(memory.snapshot("Quartz", None).unwrap().entries.is_empty());
            assert!(
                memory
                    .recall("project", &[], 900)
                    .unwrap()
                    .contains("Topaz")
            );
            memory.forget(fact.id).unwrap();
            assert!(
                !memory
                    .recall("project", &[], 900)
                    .unwrap()
                    .contains("Topaz")
            );
            memory.set_enabled(false).unwrap();
            memory.record("Private meeting", "Okay").unwrap();
            assert!(memory.recall("PostgreSQL", &[], 900).unwrap().is_empty());
            assert!(memory.snapshot("private", None).unwrap().entries.is_empty());
            memory.clear().unwrap();
        }
        {
            let memory = Memory::open(&db).unwrap();
            let snapshot = memory.snapshot("", None).unwrap();
            assert!(!snapshot.enabled);
            assert!(snapshot.entries.is_empty());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn query_syntax_is_data_and_recent_episodes_are_excluded() {
        let memory = Memory::open(Path::new(":memory:")).unwrap();
        memory.record("Quartz project", "A useful reply").unwrap();
        let query = "Quartz \" OR * (project)";
        assert!(memory.recall(query, &[], 900).unwrap().contains("Quartz"));
        let recent = [crate::ollama::Message {
            role: crate::ollama::Role::User,
            content: "Quartz project".into(),
        }];
        assert!(memory.recall(query, &recent, 900).unwrap().is_empty());
    }

    #[test]
    fn identity_questions_recall_prior_introductions() {
        let memory = Memory::open(Path::new(":memory:")).unwrap();
        memory
            .record("I am Morgan Smith your developer", "Welcome.")
            .unwrap();
        for index in 0..20 {
            memory
                .record(&format!("Unrelated question {index}"), "Okay.")
                .unwrap();
        }
        memory.record("who am i?", "You are the user.").unwrap();
        for question in [
            "Who am I?",
            "who ami",
            "What is my name?",
            "Do you know who I am?",
        ] {
            let recalled = memory.recall(question, &[], 900).unwrap();
            assert!(recalled.contains("Morgan Smith"), "{question}: {recalled}");
        }
        memory.set_enabled(false).unwrap();
        assert!(memory.recall("Who am I?", &[], 900).unwrap().is_empty());
    }
}
