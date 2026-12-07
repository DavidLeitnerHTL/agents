use super::messages;
use super::sources::{parse, stamp, Job, Kind};
use super::{Provider, Session, TitleInfo};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) fn cos_project_hints(path: &Path) -> Result<Vec<(String, String)>> {
    let index = Index::reader(path)?;
    let mut statement = index.0.prepare(
        "SELECT session, min(folder) FROM project_hints WHERE session GLOB 'cos:*'
         GROUP BY session HAVING count(DISTINCT folder) = 1",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS files (
  path TEXT PRIMARY KEY, stamp TEXT NOT NULL, offset INTEGER NOT NULL,
  anchor INTEGER NOT NULL, session TEXT NOT NULL, data TEXT, priority INTEGER NOT NULL,
  at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS files_by_session ON files(session, priority, at DESC) WHERE data IS NOT NULL;
CREATE VIEW IF NOT EXISTS sessions AS
  SELECT session, data, at FROM files f WHERE f.data IS NOT NULL AND f.path = (
    SELECT path FROM files WHERE session = f.session AND data IS NOT NULL
    ORDER BY priority, at DESC, path LIMIT 1
  );
CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY, path TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE,
  session TEXT NOT NULL, message_key TEXT NOT NULL, role TEXT NOT NULL,
  body TEXT NOT NULL, at INTEGER NOT NULL, UNIQUE(path, message_key)
);
CREATE INDEX IF NOT EXISTS messages_by_session ON messages(session, at, id);
CREATE VIRTUAL TABLE IF NOT EXISTS answers USING fts5(
  body, content='messages', content_rowid='id', tokenize='unicode61', prefix='2 3 4'
);
CREATE TRIGGER IF NOT EXISTS answers_insert AFTER INSERT ON messages BEGIN
  INSERT INTO answers(rowid,body) VALUES(new.id,new.body);
END;
CREATE TRIGGER IF NOT EXISTS answers_delete AFTER DELETE ON messages BEGIN
  INSERT INTO answers(answers,rowid,body) VALUES('delete',old.id,old.body);
END;
CREATE TRIGGER IF NOT EXISTS answers_update AFTER UPDATE OF body ON messages BEGIN
  INSERT INTO answers(answers,rowid,body) VALUES('delete',old.id,old.body);
  INSERT INTO answers(rowid,body) VALUES(new.id,new.body);
END;
CREATE TABLE IF NOT EXISTS pins (
  folder TEXT NOT NULL, kind TEXT NOT NULL, target TEXT NOT NULL, title TEXT NOT NULL,
  PRIMARY KEY(folder, kind, target)
);
CREATE TABLE IF NOT EXISTS project_hints (
  path TEXT PRIMARY KEY REFERENCES files(path) ON DELETE CASCADE,
  session TEXT NOT NULL, folder TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS project_hints_by_session ON project_hints(session);
CREATE TABLE IF NOT EXISTS cos_overrides (
  path TEXT PRIMARY KEY REFERENCES files(path) ON DELETE CASCADE,
  session TEXT NOT NULL, message_key TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS cos_overrides_by_message ON cos_overrides(session, message_key);
CREATE VIEW IF NOT EXISTS visible_messages AS
  SELECT * FROM messages m WHERE NOT EXISTS (
    SELECT 1 FROM cos_overrides o
    WHERE o.session = m.session AND o.message_key = m.message_key AND o.path != m.path
  );
CREATE VIEW IF NOT EXISTS project_sessions AS
  SELECT session, at, CASE WHEN json_extract(data, '$.folder') = '' THEN
      json_set(data, '$.folder', coalesce((
        SELECT folder FROM project_hints h WHERE h.session = s.session ORDER BY path LIMIT 1
      ), ''))
    ELSE data END AS data
  FROM sessions s;";

pub(super) struct Index(Connection);

pub(super) type Pins = HashMap<(String, String, String), String>;

#[derive(Default)]
struct Cursor {
    stamp: String,
    offset: u64,
    anchor: i64,
    key: String,
    data: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Hit {
    pub(super) session: Session,
    pub(super) id: i64,
    #[serde(rename = "messageKey")]
    pub(super) message_key: String,
    pub(super) role: String,
    pub(super) snippet: String,
    at: i64,
}

#[derive(Serialize)]
pub(crate) struct Passage {
    id: i64,
    role: String,
    text: String,
    preview: Option<&'static str>,
}

impl Index {
    pub(super) fn writer(path: &Path) -> Result<Self> {
        fs::create_dir_all(path.parent().ok_or("Missing index directory")?)?;
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(3))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
        )?;
        db.execute_batch(SCHEMA)?;
        Ok(Self(db))
    }

    pub(super) fn reader(path: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(1))?;
        Ok(Self(db))
    }

    fn cursor(&self, path: &str) -> Result<Cursor> {
        Ok(self
            .0
            .prepare_cached("SELECT stamp, offset, anchor, session, data FROM files WHERE path=?1")?
            .query_row(
                [path],
                |row| {
                    Ok(Cursor {
                        stamp: row.get(0)?,
                        offset: row.get(1)?,
                        anchor: row.get(2)?,
                        key: row.get(3)?,
                        data: row.get(4)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    pub(super) fn import(&mut self, job: &Job) -> Result<bool> {
        let path = job.path.to_str().ok_or("Invalid source path")?;
        let meta = fs::symlink_metadata(&job.path)?;
        if !meta.is_file() {
            return Ok(self.0.execute("DELETE FROM files WHERE path=?1", [path])? != 0);
        }
        let (size, modified, created) = stamp(&meta);
        let version = if matches!(job.kind, Kind::Cos { .. }) {
            "cos3|"
        } else {
            ""
        };
        let stamp = format!("{version}{created:?}|{size}|{modified:?}");
        let cursor = self.cursor(path)?;
        let scope_changed = match &job.kind {
            Kind::Codex { account, .. } => {
                !cursor.key.is_empty() && !cursor.key.starts_with(&format!("codex:{account}:"))
            }
            Kind::Cos { key, .. } => !cursor.key.is_empty() && cursor.key != *key,
            _ => false,
        };
        let previous = cursor
            .data
            .as_ref()
            .and_then(|data| serde_json::from_str::<Session>(data).ok());
        let previous_worker = previous
            .as_ref()
            .and_then(|session| session.worker_title.as_ref());
        let cos_data = match &job.kind {
            Kind::CosMeta(current) => {
                let mut session = current.clone();
                if session.worker_title.is_none() {
                    session.worker_title = previous_worker
                        .filter(|_| previous.as_ref().is_some_and(|old| old.key == session.key))
                        .cloned();
                }
                Some(serde_json::to_string(&session)?)
            }
            _ => None,
        };
        let (title, worker_title) = match &job.kind {
            Kind::Codex {
                title,
                worker_title,
                ..
            } => (title.as_deref(), worker_title.as_ref()),
            _ => (None, None),
        };
        let renamed = previous.as_ref().and_then(|session| {
            let mut updated = session.clone();
            if let Some(title) = title {
                updated.set_title(title);
                updated.named = true;
            }
            if let Some(title) = worker_title {
                updated.worker_title = Some(title.clone());
            }
            if updated.title == session.title
                && updated.named == session.named
                && updated.worker_title == session.worker_title
            {
                return None;
            }
            Some(updated)
        });
        if cursor.stamp == stamp
            && !scope_changed
            && cos_data
                .as_ref()
                .is_none_or(|data| cursor.data.as_ref() == Some(data))
        {
            if let Some(session) = renamed {
                self.0.execute(
                    "UPDATE files SET data=?1 WHERE path=?2",
                    params![serde_json::to_string(&session)?, path],
                )?;
                return Ok(true);
            }
            return Ok(false);
        }
        let mut rows = Vec::new();
        let mut offset = 0;
        let mut anchor = 0;
        let mut append = false;
        let mut session = None;
        let mut key = String::new();
        let mut override_key = None;
        let priority = match &job.kind {
            Kind::CosMeta(current) => {
                session = Some(current.clone());
                0
            }
            Kind::Cos {
                key: parent,
                legacy,
            } => {
                let raw = parse(&fs::read(&job.path)?).ok_or("Incomplete CoS message")?;
                key = parent.clone();
                if *legacy {
                    rows.extend(
                        raw.as_object()
                            .into_iter()
                            .flat_map(|obj| obj.values())
                            .filter_map(messages::cos),
                    );
                } else {
                    override_key = messages::cos_key(&raw);
                    rows.extend(messages::cos(&raw));
                }
                0
            }
            Kind::Claude { .. } | Kind::Codex { .. } => {
                let mut file = File::open(&job.path)?;
                let old_stamp = cursor.stamp.split('|').collect::<Vec<_>>();
                append = !scope_changed
                    && cursor.offset > 0
                    && old_stamp.first().copied() == stamp.split('|').next()
                    && old_stamp
                        .get(1)
                        .and_then(|size| size.parse::<u64>().ok())
                        .is_some_and(|old| size > old)
                    && anchor_at(&mut file, cursor.offset).ok() == Some(cursor.anchor);
                if append {
                    offset = cursor.offset;
                    session = cursor
                        .data
                        .as_ref()
                        .map(|data| serde_json::from_str(data))
                        .transpose()?;
                }
                file.seek(SeekFrom::Start(offset))?;
                let mut reader =
                    BufReader::with_capacity(256 * 1024, (&mut file).take(size - offset));
                let mut bytes = Vec::new();
                loop {
                    bytes.clear();
                    let read = reader.read_until(b'\n', &mut bytes)?;
                    if read == 0 {
                        break;
                    }
                    rows.extend(messages::journal(job, &bytes, offset, &mut session));
                    if bytes.last() != Some(&b'\n') {
                        break;
                    }
                    offset += read as u64;
                }
                anchor = anchor_at(&mut file, offset)?;
                match &job.kind {
                    Kind::Claude { parent: Some(_) } => 2,
                    Kind::Codex { archived: true, .. } => 1,
                    _ => 0,
                }
            }
        };
        if let Some(session) = &mut session {
            key.clone_from(&session.key);
            if let Some(title) = title {
                session.set_title(title);
                session.named = true;
            }
            if let Some(title) = worker_title.or(previous_worker.filter(|_| {
                !scope_changed && previous.as_ref().is_some_and(|old| old.key == session.key)
            })) {
                session.worker_title = Some(title.clone());
            }
            if session.at == 0 {
                session.at = modified
                    .map(chrono::DateTime::<chrono::Utc>::from)
                    .map(|at| at.timestamp_millis())
                    .unwrap_or_default();
            }
            if priority == 2 {
                session.can_continue = false;
            }
        } else if append {
            key = cursor.key;
        }
        let at = session.as_ref().map_or(0, |row| row.at);
        let data = session.as_ref().map(serde_json::to_string).transpose()?;
        let tx = self.0.transaction()?;
        if !append {
            // Keep surviving message IDs stable for open search results.
            let keep: HashSet<_> = rows.iter().map(|row| row.key.as_str()).collect();
            let obsolete = {
                let mut stmt = tx.prepare_cached("SELECT id,message_key FROM messages WHERE path=?1")?;
                let existing = stmt.query_map([path], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?;
                existing.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for (id, message_key) in obsolete {
                if scope_changed || !keep.contains(message_key.as_str()) {
                    tx.execute("DELETE FROM messages WHERE id=?1", [id])?;
                }
            }
        }
        tx.execute(
            "INSERT INTO files VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(path) DO UPDATE SET stamp=excluded.stamp, offset=excluded.offset,
               anchor=excluded.anchor, session=excluded.session, data=excluded.data,
               priority=excluded.priority, at=excluded.at",
            params![path, stamp, offset, anchor, key, data, priority, at],
        )?;
        if matches!(job.kind, Kind::Cos { .. }) {
            if let Some(message_key) = override_key {
                tx.execute(
                    "INSERT OR REPLACE INTO cos_overrides VALUES(?1,?2,?3)",
                    params![path, key, message_key],
                )?;
            } else {
                tx.execute("DELETE FROM cos_overrides WHERE path=?1", [path])?;
            }
            if let Some(folder) = rows.iter().find_map(messages::orchestra_folder) {
                tx.execute(
                    "INSERT OR REPLACE INTO project_hints VALUES(?1,?2,?3)",
                    params![path, key, folder],
                )?;
            } else {
                tx.execute("DELETE FROM project_hints WHERE path=?1", [path])?;
            }
        }
        if !key.is_empty() {
            let mut insert = tx.prepare_cached(
                "INSERT INTO messages(path,session,message_key,role,body,at) VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(path,message_key) DO UPDATE SET body=excluded.body, at=excluded.at,
                   role=excluded.role, session=excluded.session
                 WHERE body != excluded.body OR at != excluded.at OR role != excluded.role
                   OR session != excluded.session",
            )?;
            for row in rows {
                insert.execute(params![path, key, row.key, row.role, row.body, row.at])?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    pub(super) fn prune(&mut self, seen: &HashSet<PathBuf>) -> Result<bool> {
        let paths = self
            .0
            .prepare("SELECT path FROM files")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let missing: Vec<_> = paths
            .into_iter()
            .filter(|path| {
                let path = Path::new(path);
                !seen.contains(path)
                    && match fs::symlink_metadata(path) {
                        Ok(meta) => !meta.is_file(),
                        Err(error) => error.kind() == io::ErrorKind::NotFound,
                    }
            })
            .collect();
        if missing.is_empty() {
            return Ok(false);
        }
        let tx = self.0.transaction()?;
        for path in missing {
            tx.execute("DELETE FROM files WHERE path=?1", [path])?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub(super) fn sessions(&self) -> Result<Vec<Session>> {
        let mut query = self
            .0
            .prepare("SELECT data FROM project_sessions ORDER BY at DESC, session")?;
        let mut rows = query.query([])?;
        let mut sessions = Vec::new();
        while let Some(row) = rows.next()? {
            sessions.push(serde_json::from_str(&row.get::<_, String>(0)?)?);
        }
        Ok(sessions)
    }

    pub(super) fn session(&self, key: &str) -> Result<Option<Session>> {
        let data = self
            .0
            .query_row(
                "SELECT data FROM project_sessions WHERE session=?1",
                [key],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(data.map(|data| serde_json::from_str(&data)).transpose()?)
    }

    pub(super) fn session_at(&self, path: &Path) -> Result<Option<Session>> {
        let data = self
            .0
            .query_row(
                "SELECT data FROM files WHERE path=?1 AND data IS NOT NULL",
                [path.to_string_lossy().as_ref()],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(data.map(|data| serde_json::from_str(&data)).transpose()?)
    }

    pub(super) fn title_info(&self, session: &Session) -> Result<TitleInfo> {
        const PREVIEW_LIMIT: usize = 4_096;
        let path = (session.provider != Provider::Cos).then(|| session.source.to_string_lossy());
        let mut prompt: Option<String> = self
            .0
            .prepare_cached(
                "SELECT substr(body,1,?3) FROM visible_messages
             WHERE session=?1 AND role='user' AND (?2 IS NULL OR path=?2)
             ORDER BY at,id LIMIT 1",
            )?
            .query_row(params![session.key, path, PREVIEW_LIMIT + 1], |row| row.get(0))
            .optional()?;
        let session_title = match session.provider {
            Provider::Cos => session.named,
            Provider::Claude => {
                session.named
                    || session.title_is_metadata
                    || prompt.as_ref().is_some_and(|prompt| {
                        let first: String = prompt
                            .trim()
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .trim()
                            .chars()
                            .take(180)
                            .collect();
                        session.title != first
                    })
            }
            Provider::Codex => session.named && prompt.is_none(),
        };
        if let Some(prompt) = &mut prompt {
            if prompt.chars().count() > PREVIEW_LIMIT {
                let end = prompt.char_indices().nth(PREVIEW_LIMIT - 1).unwrap().0;
                prompt.truncate(end);
                prompt.push('…');
            }
        }
        Ok(TitleInfo {
            worker_title: session.worker_title.clone(),
            session_title: (session_title && !session.title.is_empty())
                .then(|| session.title.clone()),
            prompt,
        })
    }

    pub(super) fn search(&self, query: &str) -> Result<Vec<Hit>> {
        let Some(query) = prefix_query(query) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.0.prepare(
            "WITH matches AS MATERIALIZED (
               SELECT m.id, m.session, m.message_key, m.role, m.at, rank
               FROM answers JOIN visible_messages m ON m.id=answers.rowid
               WHERE answers MATCH ?1 AND EXISTS (
                 SELECT 1 FROM files f WHERE f.session=m.session AND f.data IS NOT NULL
               )
               ORDER BY rank LIMIT 240
             ), unique_matches AS (
               SELECT *, row_number() OVER (PARTITION BY session,message_key ORDER BY rank,at DESC) AS copy
               FROM matches
             ), selected AS MATERIALIZED (
               SELECT s.data, m.id, m.role, m.at, m.message_key, m.rank
               FROM unique_matches m JOIN project_sessions s ON s.session=m.session
               WHERE m.copy=1 ORDER BY m.rank,m.at DESC,m.id DESC LIMIT 40
             )
             SELECT m.data,m.id,m.role,substr(snippet(answers,0,'','',' … ',32),1,1000),
                    m.at,m.message_key
             FROM selected m CROSS JOIN answers ON answers.rowid=m.id
             WHERE answers MATCH ?1 ORDER BY m.rank,m.at DESC,m.id DESC",
        )?;
        let mut rows = stmt.query([query])?;
        let mut hits = Vec::new();
        let mut titles = HashMap::new();
        while let Some(row) = rows.next()? {
            let mut session: Session = serde_json::from_str(&row.get::<_, String>(0)?)?;
            if !titles.contains_key(&session.key) {
                titles.insert(session.key.clone(), self.title_info(&session)?);
            }
            session.title_info = titles.get(&session.key).cloned();
            hits.push(Hit {
                session,
                id: row.get(1)?,
                role: row.get(2)?,
                snippet: row.get(3)?,
                at: row.get(4)?,
                message_key: row.get(5)?,
            });
        }
        Ok(hits)
    }

    pub(super) fn passages(
        &self,
        key: &str,
        message: Option<i64>,
        message_key: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<Passage>> {
        // The match and surrounding messages must come from the same read snapshot.
        let tx = self.0.unchecked_transaction()?;
        let excerpt = match (message, query.and_then(prefix_query)) {
            (Some(id), Some(query)) => {
                let hit = tx
                    .query_row(
                    "SELECT CASE WHEN length(m.body)>64000
                        THEN substr(snippet(answers,0,'','',' … ',64),1,64000)
                        ELSE NULL END
                     FROM answers JOIN visible_messages m ON m.id=answers.rowid
                     WHERE answers MATCH ?1 AND m.id=?2 AND m.session=?3
                       AND (?4 IS NULL OR m.message_key=?4)",
                        params![query, id, key, message_key],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .optional()?;
                let Some(hit) = hit else {
                    return Ok(Vec::new());
                };
                hit
            }
            _ => None,
        };
        let mut stmt = tx.prepare(
            "WITH copies AS (
               SELECT id,at,message_key,
                 row_number() OVER (PARTITION BY message_key ORDER BY
                   CASE WHEN id=?2 THEN 0 ELSE 1 END, id DESC) AS copy
               FROM visible_messages WHERE session=?1
             ), ordered AS (
               SELECT id,message_key,row_number() OVER (ORDER BY at,id) AS position
               FROM copies WHERE copy=1
             )
             SELECT m.id,m.role,substr(m.body,1,64000),length(m.body)>64000 FROM (
               SELECT * FROM ordered
               WHERE ?2 IS NULL OR EXISTS (SELECT 1 FROM ordered WHERE id=?2
                 AND (?3 IS NULL OR message_key=?3))
               ORDER BY abs(position-coalesce((SELECT position FROM ordered WHERE id=?2),
                 (SELECT max(position) FROM ordered))), position DESC LIMIT 24
             ) AS selected JOIN messages m ON m.id=selected.id ORDER BY selected.position",
        )?;
        let rows = stmt.query_map(params![key, message, message_key], |row| {
            Ok(Passage {
                id: row.get(0)?,
                role: row.get(1)?,
                text: row.get(2)?,
                preview: row.get::<_, bool>(3)?.then_some("truncated"),
            })
        })?;
        let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        if let (Some(id), Some(excerpt)) = (message, excerpt) {
            if let Some(row) = rows.iter_mut().find(|row| row.id == id) {
                row.text = excerpt;
                row.preview = Some("excerpt");
            }
        }
        Ok(rows)
    }

    pub(super) fn pins(&self) -> Result<Pins> {
        let mut stmt = self
            .0
            .prepare("SELECT folder, kind, target, title FROM pins")?;
        let rows = stmt.query_map([], |row| {
            Ok(((row.get(0)?, row.get(1)?, row.get(2)?), row.get(3)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<Pins>>()?)
    }

    pub(super) fn pin(
        &self,
        folder: &str,
        kind: &str,
        target: &str,
        title: &str,
        pin: bool,
    ) -> Result<()> {
        if pin {
            self.0.execute(
                "INSERT OR IGNORE INTO pins VALUES(?1,?2,?3,?4)",
                params![folder, kind, target, title],
            )?;
        } else {
            self.0.execute(
                "DELETE FROM pins WHERE folder=?1 AND kind=?2 AND target=?3",
                params![folder, kind, target],
            )?;
        }
        Ok(())
    }
}

fn anchor_at(file: &mut File, offset: u64) -> io::Result<i64> {
    let mut hasher = DefaultHasher::new();
    let len = offset.min(256) as usize;
    let mut buf = [0; 256];
    for pos in [0, offset - len as u64] {
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut buf[..len])?;
        buf[..len].hash(&mut hasher);
    }
    Ok(hasher.finish() as i64)
}

fn prefix_query(query: &str) -> Option<String> {
    let query = query
        .char_indices()
        .nth(250)
        .map_or(query, |(end, _)| &query[..end]);
    let words: Vec<_> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(10)
        .collect();
    if words.iter().map(|word| word.chars().count()).sum::<usize>() < 2 {
        return None;
    }
    let mut terms: Vec<_> = words
        .into_iter()
        .map(|word| format!("\"{word}\""))
        .collect();
    if query.ends_with(char::is_alphanumeric) {
        terms.last_mut()?.push('*');
    }
    Some(terms.join(" AND "))
}
