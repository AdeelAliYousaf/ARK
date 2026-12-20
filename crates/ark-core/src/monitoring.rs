use crate::{internet, memory::Memory};
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Serialize)]
pub struct Monitor {
    pub id: i64,
    pub query: String,
    pub interval_minutes: u32,
    pub next_check: i64,
    pub last_check: Option<i64>,
    pub last_change: Option<i64>,
    pub status: String,
    pub changes: u32,
}

fn db_error(_: rusqlite::Error) -> String {
    "Internet monitoring database operation failed.".into()
}
fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Monitor> {
    Ok(Monitor {
        id: row.get(0)?,
        query: row.get(1)?,
        interval_minutes: row.get(2)?,
        next_check: row.get(3)?,
        last_check: row.get(4)?,
        last_change: row.get(5)?,
        status: row.get(6)?,
        changes: row.get(7)?,
    })
}
const SELECT: &str = "SELECT id,query,interval_minutes,next_check,last_check,last_change,status,changes FROM internet_monitors";

impl Memory {
    pub fn monitors(&self) -> Result<Vec<Monitor>, String> {
        let db = self.connection()?;
        let mut statement = db
            .prepare(&format!("{SELECT} ORDER BY id"))
            .map_err(db_error)?;
        statement
            .query_map([], read)
            .map_err(db_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_error)
    }
    pub fn add_monitor(&self, query: &str, interval_minutes: u32) -> Result<(), String> {
        let query = query.trim();
        if query.is_empty()
            || !internet::eligible(query)
            || !(15..=10080).contains(&interval_minutes)
        {
            return Err(
                "Enter a public URL or topic, with an interval of 15 to 10080 minutes.".into(),
            );
        }
        let db = self.connection()?;
        let count: u32 = db
            .query_row("SELECT count(*) FROM internet_monitors", [], |r| r.get(0))
            .map_err(db_error)?;
        if count >= 12 {
            return Err("ARK supports up to 12 monitors on this device.".into());
        }
        db.execute("INSERT INTO internet_monitors (query,interval_minutes) VALUES (?,?) ON CONFLICT(query) DO UPDATE SET interval_minutes=excluded.interval_minutes, next_check=0", params![query, interval_minutes]).map_err(db_error)?;
        Ok(())
    }
    pub fn remove_monitor(&self, id: i64) -> Result<(), String> {
        self.connection()?
            .execute("DELETE FROM internet_monitors WHERE id=?", [id])
            .map_err(db_error)?;
        Ok(())
    }
    pub fn due_monitor(&self) -> Result<Option<Monitor>, String> {
        self.connection()?.query_row(&format!("{SELECT} WHERE (SELECT enabled FROM settings WHERE id=1)=1 AND next_check<=? ORDER BY next_check,id LIMIT 1"), [Utc::now().timestamp()], read).optional().map_err(db_error)
    }
    pub fn finish_monitor(
        &self,
        monitor: &Monitor,
        report: &internet::Report,
    ) -> Result<(), String> {
        let now = Utc::now().timestamp();
        let mut sources: Vec<_> = report
            .sources
            .iter()
            .filter(|source| source.extracted)
            .map(|source| (&source.url, &source.evidence))
            .collect();
        sources.sort();
        let mut hasher = Sha256::new();
        for (url, evidence) in &sources {
            hasher.update(url.as_bytes());
            hasher.update([0]);
            hasher.update(evidence.as_bytes());
            hasher.update([0]);
        }
        let digest = format!("{:x}", hasher.finalize());
        let db = self.connection()?;
        if sources.is_empty() {
            db.execute("UPDATE internet_monitors SET last_check=?,next_check=?,status='No readable evidence; retry scheduled' WHERE id=? AND next_check=?", params![now,now+900,monitor.id,monitor.next_check]).map_err(db_error)?;
        } else {
            let next = now + i64::from(monitor.interval_minutes) * 60;
            db.execute("UPDATE internet_monitors SET last_check=?1,next_check=?2,status=CASE WHEN digest IS NULL THEN 'Baseline established' WHEN digest=?3 THEN 'No evidence change' ELSE 'Evidence changed' END,changes=changes+CASE WHEN digest IS NOT NULL AND digest<>?3 THEN 1 ELSE 0 END,last_change=CASE WHEN digest IS NOT NULL AND digest<>?3 THEN ?1 ELSE last_change END,digest=?3 WHERE id=?4 AND next_check=?5", params![now,next,digest,monitor.id,monitor.next_check]).map_err(db_error)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monitors_are_authorized_and_persist_change_state() {
        let memory = Memory::open(std::path::Path::new(":memory:")).unwrap();
        assert!(memory.add_monitor("http://127.0.0.1", 15).is_err());
        memory.add_monitor("https://example.org/", 15).unwrap();
        let monitor = memory.due_monitor().unwrap().unwrap();
        let mut report = internet::Report {
            mode: internet::Mode::Balanced,
            query: monitor.query.clone(),
            sources: vec![internet::Source {
                url: monitor.query.clone(),
                title: "Example".into(),
                evidence: "first".into(),
                retrieved_at: Utc::now().to_rfc3339(),
                published_at: None,
                extracted: true,
            }],
            errors: vec![],
            duration_ms: 0,
            cached: false,
            available_memory_mb: None,
            concurrency: 1,
        };
        memory.finish_monitor(&monitor, &report).unwrap();
        assert!(report.citation_warning("Supported claim [1]").is_none());
        assert!(report.citation_warning("Unsupported source [2]").is_some());
        assert!(report.citation_warning("No citation").is_some());
        let baseline = memory.monitors().unwrap().remove(0);
        assert_eq!(baseline.changes, 0);
        report.sources[0].evidence = "second".into();
        memory.finish_monitor(&baseline, &report).unwrap();
        let changed = memory.monitors().unwrap().remove(0);
        assert_eq!(changed.changes, 1);
        memory.finish_monitor(&changed, &report).unwrap();
        assert_eq!(memory.monitors().unwrap()[0].changes, 1);
        memory.set_enabled(false).unwrap();
        assert!(memory.due_monitor().unwrap().is_none());
        memory.remove_monitor(monitor.id).unwrap();
        assert!(memory.monitors().unwrap().is_empty());
    }
}
