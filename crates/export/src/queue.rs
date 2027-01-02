//! The persistent export queue (G44/G66): jobs and their photos in SQLite,
//! so an export survives a restart, failed photos can be retried and new
//! exports wait behind a running one (Capture One's process queue).
//!
//! The queue stores state only; rendering stays with the caller. Each photo
//! records its planned output path before rendering. Outputs are published
//! atomically and never overwrite (see [`crate::output::write_new_output`]),
//! but an export with separate files is complete only after `item_done`.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum JobState {
    /// Waiting behind the running job.
    Queued,
    Running,
    /// Every photo exported.
    Done,
    /// Finished with failed photos (retryable).
    Failed,
    /// Cancelled by the user; the remaining photos can be resumed.
    Cancelled,
    /// The app quit or crashed while the job ran; resumable.
    Interrupted,
    /// Held by the user: the queue passes it by; resuming keeps its place.
    Paused,
    /// Being queued (`stage_all`): its photos' snapshots are still written.
    /// Neither listed nor run until `commit_staged`; a restart drops it.
    Pinning,
}

/// How a run of a job ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    /// Every photo of the run was tried.
    Completed,
    /// Stopped by the user; the remaining photos can be resumed.
    Cancelled,
    /// Paused by the user after the photos in progress.
    Paused,
}

impl JobState {
    fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::Done => "done",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
            JobState::Interrupted => "interrupted",
            JobState::Paused => "paused",
            JobState::Pinning => "pinning",
        }
    }
    fn parse(text: &str) -> Result<Self> {
        Ok(match text {
            "queued" => JobState::Queued,
            "running" => JobState::Running,
            "done" => JobState::Done,
            "failed" => JobState::Failed,
            "cancelled" => JobState::Cancelled,
            "interrupted" => JobState::Interrupted,
            "paused" => JobState::Paused,
            "pinning" => JobState::Pinning,
            other => anyhow::bail!("Unknown export job state {other}"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemState {
    Pending,
    Running,
    Done,
    Failed,
}

impl ItemState {
    fn as_str(self) -> &'static str {
        match self {
            ItemState::Pending => "pending",
            ItemState::Running => "running",
            ItemState::Done => "done",
            ItemState::Failed => "failed",
        }
    }
    fn parse(text: &str) -> Result<Self> {
        Ok(match text {
            "pending" => ItemState::Pending,
            "running" => ItemState::Running,
            "done" => ItemState::Done,
            "failed" => ItemState::Failed,
            other => anyhow::bail!("Unknown export item state {other}"),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub index: usize,
    pub path: String,
    pub state: ItemState,
    pub output: Option<PathBuf>,
    pub error: Option<String>,
    pub attempts: u32,
    /// How its file ended when it was not simply written ("If a file
    /// exists": skipped, replaced, kept both); None for a plain write.
    pub outcome: Option<crate::existing_files::Outcome>,
    /// The files of the photo (its main file, each mask file) whose JPEG
    /// size limit could not be met: the smallest file was written
    /// (`ExportSettings::max_file_kb`); empty otherwise.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub size_limit_misses: Vec<crate::size_limit::SizeLimitNotice>,
    /// When the last attempt started and ended (Unix ms), for durations.
    pub started_ms: Option<i64>,
    pub finished_ms: Option<i64>,
}

/// A photo of a job that did not export, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub path: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub label: String,
    pub state: JobState,
    /// The caller's export request (settings, destination, recipes), as JSON.
    /// Not sent to the interface (it can carry whole recipes).
    #[serde(skip_serializing)]
    pub request: serde_json::Value,
    pub created_at: String,
    pub total: usize,
    pub done: usize,
    pub failed: usize,
    /// Of `done`: photos not exported because their file existed or was
    /// unchanged ("If a file exists": Skip, Replace if changed).
    pub skipped: usize,
    /// Of `done`: previous exports replaced (Replace if changed).
    pub replaced: usize,
    /// Of `done`: exported under a numbered name because the file at their
    /// name was not a previous export of the photo or is a photo of a
    /// library (Replace if changed).
    pub kept_both: usize,
    /// The failed photos in job order, for the interface to list.
    pub failures: Vec<Failure>,
    /// The files written above their JPEG size limit (the smallest file was
    /// written), in job order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub size_limit_misses: Vec<crate::size_limit::SizeLimitNotice>,
    /// The job itself failed to run, even if some or all photos were done.
    pub error: Option<String>,
}

const QUEUE_VERSION: u32 = 7;

/// The notices a `size_limit_miss` column holds (unreadable: none).
fn read_notices(json: &str) -> Vec<crate::size_limit::SizeLimitNotice> {
    serde_json::from_str(json).unwrap_or_default()
}

pub struct ExportQueue {
    conn: Connection,
}

/// One photo's output name and receipts, recorded before each publication.
#[derive(Debug)]
pub struct PartialExport {
    pub output: PathBuf,
    pub slot: PathBuf,
    pub outcome: crate::existing_files::Outcome,
    pub previous: Option<crate::existing_files::Recorded>,
    files: std::collections::HashMap<PathBuf, String>,
}

impl PartialExport {
    /// Missing files still need writing. Never accept a replaced output,
    /// a symlink or a file that appeared in a missing mask's place.
    pub fn published(&self, path: &Path) -> Result<Option<crate::output::Written>> {
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        let changed = || format!("{} changed or belongs to another export", path.display());
        ensure!(meta.is_file(), "{}", changed());
        let digest = self.files.get(path).with_context(changed)?;
        let sha256 = rawtonic_fs::sha256_hex_read(&mut std::fs::File::open(path)?)?;
        ensure!(&sha256 == digest, "{}", changed());
        Ok(Some(crate::output::Written {
            size: meta.len(),
            sha256,
        }))
    }
}

impl ExportQueue {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("Cannot open the export queue {}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
        )?;
        let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            version <= QUEUE_VERSION,
            "The export queue is from a newer Rawtonic (version {version})"
        );
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS jobs(
               seq INTEGER PRIMARY KEY AUTOINCREMENT,
               id TEXT NOT NULL UNIQUE,
               label TEXT NOT NULL,
               state TEXT NOT NULL,
               request TEXT NOT NULL,
               created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
             CREATE TABLE IF NOT EXISTS items(
               job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
               idx INTEGER NOT NULL,
               path TEXT NOT NULL,
               state TEXT NOT NULL DEFAULT 'pending',
               output TEXT,
               error TEXT,
               attempts INTEGER NOT NULL DEFAULT 0,
               started_ms INTEGER,
               finished_ms INTEGER,
               snapshot TEXT,
               outcome TEXT,
               size_limit_miss TEXT, -- JSON list of SizeLimitNotice
               PRIMARY KEY(job_id, idx));
             CREATE TABLE IF NOT EXISTS output_parts(
               job_id TEXT NOT NULL, idx INTEGER NOT NULL,
               output TEXT NOT NULL, slot TEXT NOT NULL, outcome TEXT NOT NULL,
               file TEXT NOT NULL, digest TEXT NOT NULL,
               PRIMARY KEY(job_id,idx,file),
               FOREIGN KEY(job_id,idx) REFERENCES items(job_id,idx) ON DELETE CASCADE);",
        )?;
        if version < 2 {
            // Version 1 created `items` without the timing columns.
            let tx = conn.unchecked_transaction()?;
            let has_timing: bool = tx.query_row(
                "SELECT count(*) FROM pragma_table_info('items') WHERE name='started_ms'",
                [],
                |r| r.get(0),
            )?;
            if !has_timing {
                tx.execute_batch(
                    "ALTER TABLE items ADD COLUMN started_ms INTEGER;
                     ALTER TABLE items ADD COLUMN finished_ms INTEGER;",
                )?;
            }
            tx.execute_batch("PRAGMA user_version=2;")?;
            tx.commit()?;
        }
        if version < 3 {
            // Versions 1 and 2 kept no snapshot of a photo's inputs.
            let tx = conn.unchecked_transaction()?;
            let has_snapshot: bool = tx.query_row(
                "SELECT count(*) FROM pragma_table_info('items') WHERE name='snapshot'",
                [],
                |r| r.get(0),
            )?;
            if !has_snapshot {
                tx.execute_batch("ALTER TABLE items ADD COLUMN snapshot TEXT;")?;
            }
            tx.execute_batch("PRAGMA user_version=3;")?;
            tx.commit()?;
        }
        if version < 4 {
            // Versions 1 to 3 had no "If a file exists" outcomes.
            let tx = conn.unchecked_transaction()?;
            let has_outcome: bool = tx.query_row(
                "SELECT count(*) FROM pragma_table_info('items') WHERE name='outcome'",
                [],
                |r| r.get(0),
            )?;
            if !has_outcome {
                tx.execute_batch("ALTER TABLE items ADD COLUMN outcome TEXT;")?;
            }
            tx.execute_batch("PRAGMA user_version=4;")?;
            tx.commit()?;
        }
        if version < 5 {
            let tx = conn.unchecked_transaction()?;
            let has_error: bool = tx.query_row(
                "SELECT count(*) FROM pragma_table_info('jobs') WHERE name='error'",
                [],
                |r| r.get(0),
            )?;
            if !has_error {
                tx.execute_batch("ALTER TABLE jobs ADD COLUMN error TEXT;")?;
            }
            tx.execute_batch("PRAGMA user_version=5;")?;
            tx.commit()?;
        }
        if version < 6 {
            // Versions 1 to 5 did not record a missed file size limit.
            let tx = conn.unchecked_transaction()?;
            let has_miss: bool = tx.query_row(
                "SELECT count(*) FROM pragma_table_info('items') WHERE name='size_limit_miss'",
                [],
                |r| r.get(0),
            )?;
            if !has_miss {
                tx.execute_batch("ALTER TABLE items ADD COLUMN size_limit_miss TEXT;")?;
            }
            tx.execute_batch("PRAGMA user_version=6;")?;
            tx.commit()?;
        }
        if version < 7 {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(
                "ALTER TABLE output_parts ADD COLUMN previous TEXT;
                              PRAGMA user_version=7;",
            )?;
            tx.commit()?;
        }
        Ok(Self { conn })
    }

    /// Adds a job for `paths` (one item each, in order) behind the others.
    pub fn enqueue(
        &self,
        label: &str,
        request: &serde_json::Value,
        paths: &[String],
    ) -> Result<String> {
        Ok(self.enqueue_all(&[(label, request, paths)])?.remove(0))
    }

    /// Adds `jobs` (label, request, paths) in order in one transaction: all
    /// of them are queued or, on an error, none.
    pub fn enqueue_all(
        &self,
        jobs: &[(&str, &serde_json::Value, &[String])],
    ) -> Result<Vec<String>> {
        let tx = self.conn.unchecked_transaction()?;
        let mut ids = Vec::with_capacity(jobs.len());
        for (label, request, paths) in jobs {
            ids.push(Self::insert_job(
                &tx,
                label,
                request,
                paths,
                JobState::Queued,
            )?);
        }
        tx.commit()?;
        Ok(ids)
    }

    fn insert_job(
        tx: &rusqlite::Transaction,
        label: &str,
        request: &serde_json::Value,
        paths: &[String],
        state: JobState,
    ) -> Result<String> {
        ensure!(!paths.is_empty(), "Nothing to export");
        let id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO jobs(id,label,state,request) VALUES(?,?,?,?)",
            params![id, label, state.as_str(), serde_json::to_string(request)?],
        )?;
        let mut insert = tx.prepare("INSERT INTO items(job_id,idx,path) VALUES(?,?,?)")?;
        for (index, path) in paths.iter().enumerate() {
            insert.execute(params![id, index as i64, path])?;
        }
        Ok(id)
    }

    /// Starts queueing `jobs` (label, paths) whose photos' snapshots are
    /// written next (`stage_snapshots`), a few at a time; they are neither
    /// listed nor run until `commit_staged` queues them all at once (or
    /// `discard_staged` drops them).
    pub fn stage_all(&self, jobs: &[(&str, &[String])]) -> Result<Vec<String>> {
        let tx = self.conn.unchecked_transaction()?;
        let mut ids = Vec::with_capacity(jobs.len());
        for (label, paths) in jobs {
            ids.push(Self::insert_job(
                &tx,
                label,
                &serde_json::Value::Null,
                paths,
                JobState::Pinning,
            )?);
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Keeps `snapshots` with photos `first..` of `job`, each until it is
    /// exported (`item_snapshot`).
    pub fn stage_snapshots(&self, job: &str, first: usize, snapshots: &[String]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut update =
                tx.prepare_cached("UPDATE items SET snapshot=? WHERE job_id=? AND idx=?")?;
            for (offset, snapshot) in snapshots.iter().enumerate() {
                let changed = update.execute(params![snapshot, job, (first + offset) as i64])?;
                ensure!(
                    changed == 1,
                    "No photo {} in export job {job}",
                    first + offset
                );
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Queues the staged `jobs` (id, request) together, once every photo
    /// has its snapshot: all of them or, on an error, none.
    pub fn commit_staged(&self, jobs: &[(&str, &serde_json::Value)]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (id, request) in jobs {
            let missing: i64 = tx.query_row(
                "SELECT count(*) FROM items WHERE job_id=? AND snapshot IS NULL",
                [id],
                |r| r.get(0),
            )?;
            ensure!(
                missing == 0,
                "{missing} photos of export {id} have no snapshot"
            );
            let changed = tx.execute(
                "UPDATE jobs SET request=?, state='queued' WHERE id=? AND state='pinning'",
                params![serde_json::to_string(request)?, id],
            )?;
            ensure!(changed == 1, "Export {id} is not being queued");
        }
        tx.commit()?;
        Ok(())
    }

    /// Drops staged jobs that will not be queued.
    pub fn discard_staged(&self, ids: &[String]) -> Result<()> {
        for id in ids {
            self.conn
                .execute("DELETE FROM jobs WHERE id=? AND state='pinning'", [id])?;
        }
        Ok(())
    }

    /// The snapshot a photo was queued with (`stage_snapshots`); None once
    /// it is exported (it never renders again) or when none was kept.
    pub fn item_snapshot(&self, job: &str, index: usize) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT snapshot FROM items WHERE job_id=? AND idx=?",
                params![job, index as i64],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// The oldest queued job, marked running.
    pub fn start_next(&self) -> Result<Option<Job>> {
        Ok(self.start_next_with(|_, _| false)?.into_iter().next())
    }

    /// The oldest queued job and the queued jobs right behind it that
    /// `joins` it (the same photos with other recipes), marked running to
    /// run together. A job with an invalid record fails on its own. A
    /// database-wide error leaves admission uncommitted.
    pub fn start_next_with(&self, joins: impl Fn(&Job, &Job) -> bool) -> Result<Vec<Job>> {
        let tx = self.conn.unchecked_transaction()?;
        let queued = self.ids("SELECT id FROM jobs WHERE state='queued' ORDER BY seq")?;
        let mut group: Vec<Job> = Vec::new();
        for id in queued {
            let mut job = match self.job(&id) {
                Ok(job) => job,
                Err(err) => {
                    self.fail_admission(&id, "read", err)?;
                    continue;
                }
            };
            if group.first().is_some_and(|first| !joins(first, &job)) {
                break;
            }
            if let Err(err) = self.set_state(&id, JobState::Running) {
                self.fail_admission(&id, "start", err)?;
                continue;
            }
            job.state = JobState::Running;
            group.push(job);
        }
        tx.commit()?;
        Ok(group)
    }

    fn fail_admission(&self, id: &str, action: &str, err: anyhow::Error) -> Result<()> {
        // SQLite can roll back the transaction itself, including on a
        // constraint with ROLLBACK conflict handling. Do not write in autocommit.
        if self.conn.is_autocommit()
            || err
                .downcast_ref::<rusqlite::Error>()
                .and_then(rusqlite::Error::sqlite_error_code)
                .is_some_and(|code| code != rusqlite::ErrorCode::ConstraintViolation)
        {
            return Err(err);
        }
        self.mark_failed(id, &format!("Cannot {action} queued export: {err:#}"))
    }

    /// Whether work arrived while the queue runner was finishing.
    pub fn has_queued_jobs(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE state='queued')",
            [],
            |row| row.get(0),
        )?)
    }

    /// Fails the batch before rendering, keeping completed photos and recipes for retry.
    pub fn fail(&self, job: &str, error: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.mark_failed(job, error)?;
        tx.commit()?;
        Ok(())
    }

    fn mark_failed(&self, job: &str, error: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE items SET state='failed', error=?, finished_ms=?
             WHERE job_id=? AND state!='done'",
            params![error, now_ms(), job],
        )?;
        self.conn.execute(
            "UPDATE jobs SET state='failed', error=? WHERE id=?",
            params![error, job],
        )?;
        Ok(())
    }

    /// A photo's attempt begins (before its source is read): running, timed
    /// from now, without an output until `item_started` plans one.
    pub fn item_began(&self, job: &str, index: usize) -> Result<()> {
        self.conn.execute(
            "UPDATE items SET state=?, output=NULL, outcome=NULL, size_limit_miss=NULL, attempts=attempts+1,
               started_ms=?, finished_ms=NULL WHERE job_id=? AND idx=?",
            params![ItemState::Running.as_str(), now_ms(), job, index as i64],
        )?;
        Ok(())
    }

    /// Records a photo's planned output before it is rendered. An attempt
    /// `item_began` keeps its start; otherwise this one begins here.
    pub fn item_started(&self, job: &str, index: usize, output: &Path) -> Result<()> {
        self.conn.execute(
            "UPDATE items SET output=?2,
               attempts=attempts+(state!='running'),
               started_ms=CASE WHEN state='running' AND started_ms IS NOT NULL
                 THEN started_ms ELSE ?3 END,
               state=?1, finished_ms=NULL WHERE job_id=?4 AND idx=?5",
            params![
                ItemState::Running.as_str(),
                output.to_string_lossy(),
                now_ms(),
                job,
                index as i64
            ],
        )?;
        Ok(())
    }

    /// How a photo in progress ended when its file was not simply written
    /// (skipped, replaced, kept both), with the file it concerns; kept when
    /// it is done.
    pub fn item_outcome(
        &self,
        job: &str,
        index: usize,
        outcome: crate::existing_files::Outcome,
        output: &Path,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE items SET outcome=?, output=? WHERE job_id=? AND idx=?",
            params![
                outcome.as_str(),
                output.to_string_lossy(),
                job,
                index as i64
            ],
        )?;
        Ok(())
    }

    /// A file of a photo (its main file or a mask file) stayed above the
    /// JPEG size limit at the lowest quality: the smallest file was written.
    /// Every file keeps its own notice; a second one for the same file
    /// (a retry's) replaces the first.
    pub fn item_size_limit_miss(
        &self,
        job: &str,
        index: usize,
        notice: crate::size_limit::SizeLimitNotice,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let kept: Option<String> = tx.query_row(
            "SELECT size_limit_miss FROM items WHERE job_id=? AND idx=?",
            params![job, index as i64],
            |r| r.get(0),
        )?;
        let mut notices = kept.as_deref().map(read_notices).unwrap_or_default();
        notices.retain(|kept| kept.file != notice.file);
        notices.push(notice);
        tx.execute(
            "UPDATE items SET size_limit_miss=? WHERE job_id=? AND idx=?",
            params![serde_json::to_string(&notices)?, job, index as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Reserve every member before opening any temporary file. An empty
    /// digest cannot authenticate a file. Only the main file can have a
    /// previous export approved for replacement. Never renew that approval.
    pub fn plan_family(
        &self,
        job: &str,
        index: usize,
        family: &[PathBuf],
        slot: &Path,
        outcome: crate::existing_files::Outcome,
        previous: Option<&crate::existing_files::Recorded>,
    ) -> Result<()> {
        let output = family.first().context("Missing main export")?;
        let tx = self.conn.unchecked_transaction()?;
        // An attempt stopped before the first receipt only reserved names
        // for cleanup. Replace that entire plan atomically, never a single
        // row of a family with a receipt or replacement approval.
        tx.execute(
            "DELETE FROM output_parts WHERE job_id=?1 AND idx=?2
             AND NOT EXISTS (SELECT 1 FROM output_parts WHERE job_id=?1 AND idx=?2
                             AND (digest<>'' OR previous IS NOT NULL))",
            params![job, index as i64],
        )?;
        for file in family {
            let approval = previous
                .filter(|_| file == output)
                .map(serde_json::to_string)
                .transpose()?;
            tx.execute(
                "INSERT INTO output_parts(job_id,idx,output,slot,outcome,file,digest,previous)
                VALUES (?,?,?,?,?,?,'',?) ON CONFLICT(job_id,idx,file) DO NOTHING",
                params![
                    job,
                    index as i64,
                    output.to_string_lossy(),
                    slot.to_string_lossy(),
                    outcome.as_str(),
                    file.to_string_lossy(),
                    approval
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn note_part(
        &self,
        job: &str,
        index: usize,
        output: &Path,
        slot: &Path,
        outcome: crate::existing_files::Outcome,
        file: &Path,
        digest: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO output_parts(job_id,idx,output,slot,outcome,file,digest) VALUES (?,?,?,?,?,?,?) ON CONFLICT(job_id,idx,file) DO UPDATE SET digest=excluded.digest",
            params![job,index as i64,output.to_string_lossy(),slot.to_string_lossy(),outcome.as_str(),file.to_string_lossy(),digest],
        )?;
        Ok(())
    }

    /// Only an approval or a receipt binds a retry to the old output name.
    pub fn partial_export(&self, job: &str, index: usize) -> Result<Option<PartialExport>> {
        Ok(self.recorded_family(job, index)?.filter(|plan| {
            plan.previous.is_some() || plan.files.values().any(|digest| !digest.is_empty())
        }))
    }

    // Recovery needs the temporary names even before the first receipt.
    fn recorded_family(&self, job: &str, index: usize) -> Result<Option<PartialExport>> {
        let mut query = self.conn.prepare(
            "SELECT output,slot,outcome,file,digest,previous FROM output_parts WHERE job_id=? AND idx=?",
        )?;
        let mut rows = query.query(params![job, index as i64])?;
        let mut partial = None;
        while let Some(row) = rows.next()? {
            let output = PathBuf::from(row.get::<_, String>(0)?);
            let plan = partial.get_or_insert(PartialExport {
                output: output.clone(),
                slot: PathBuf::from(row.get::<_, String>(1)?),
                outcome: crate::existing_files::Outcome::parse(&row.get::<_, String>(2)?)
                    .context("Unknown export outcome")?,
                previous: None,
                files: Default::default(),
            });
            ensure!(plan.output == output, "Inconsistent export file names");
            let file = PathBuf::from(row.get::<_, String>(3)?);
            if file == output
                && let Some(json) = row.get::<_, Option<String>>(5)?
            {
                plan.previous = Some(serde_json::from_str(&json)?);
            }
            plan.files.insert(file, row.get(4)?);
        }
        Ok(partial)
    }

    pub fn item_done(&self, job: &str, index: usize) -> Result<()> {
        self.conn.execute(
            "UPDATE items SET state=?, error=NULL, finished_ms=?, snapshot=NULL
             WHERE job_id=? AND idx=?",
            params![ItemState::Done.as_str(), now_ms(), job, index as i64],
        )?;
        Ok(())
    }

    /// Points every photo of a finished job at `output`: a job whose photos
    /// went into one file (a proof sheet) rather than a file each.
    pub fn set_outputs(&self, job: &str, output: &Path) -> Result<()> {
        self.conn.execute(
            "UPDATE items SET output=? WHERE job_id=?",
            params![output.to_string_lossy(), job],
        )?;
        Ok(())
    }

    pub fn item_failed(&self, job: &str, index: usize, error: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE items SET state=?, error=?, finished_ms=? WHERE job_id=? AND idx=?",
            params![
                ItemState::Failed.as_str(),
                error,
                now_ms(),
                job,
                index as i64
            ],
        )?;
        Ok(())
    }

    /// Ends the running job: done, failed (some photos failed), cancelled or
    /// paused. Photos that never finished go back to pending, for a later
    /// resume.
    pub fn finish(&self, job: &str, end: RunEnd) -> Result<Job> {
        self.conn.execute(
            "UPDATE items SET state='pending', started_ms=NULL
             WHERE job_id=? AND state='running'",
            [job],
        )?;
        let current = self.job(job)?;
        let state = if end == RunEnd::Cancelled {
            JobState::Cancelled
        } else if end == RunEnd::Paused && current.done + current.failed < current.total {
            JobState::Paused
        } else if current.failed > 0 {
            JobState::Failed
        } else if current.done == current.total {
            JobState::Done
        } else {
            JobState::Interrupted
        };
        self.set_state(job, state)?;
        self.job(job)
    }

    /// After a restart: running jobs become interrupted; photos whose
    /// planned output exists are finished, but one whose output is an empty
    /// file failed (`empty_output`); the temporary files
    /// of the photos that were being written are removed
    /// (`rawtonic_fs::temp`; the resumed job writes them anew). A job whose
    /// every photo is published ends as done. Returns the jobs left
    /// interrupted.
    pub fn recover(&self) -> Result<Vec<Job>> {
        // Jobs a quit or crash cut short while they were being queued.
        self.conn
            .execute("DELETE FROM jobs WHERE state='pinning'", [])?;
        let ids: Vec<String> =
            self.ids("SELECT id FROM jobs WHERE state='running' ORDER BY seq")?;
        for id in &ids {
            let job = self.job(id)?;
            let sheet = is_proof_sheet(&job);
            let separate_files = job
                .request
                .pointer("/exportSettings/exportMasks")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
                && !job.request["outputFormat"]
                    .as_str()
                    .is_some_and(|format| format.eq_ignore_ascii_case("cube"));
            for item in self.items(id)? {
                if item.state != ItemState::Running {
                    continue;
                }
                let partial = self.recorded_family(id, item.index)?;
                let mut outputs = std::collections::BTreeSet::new();
                outputs.extend(item.output.as_deref());
                if let Some(parts) = &partial {
                    outputs.extend(parts.files.keys().map(PathBuf::as_path));
                }
                for output in outputs {
                    // Only this output's temporary files go (`prefix_for`),
                    // never a file in the folder.
                    let removed = rawtonic_fs::temp::remove_leftovers_of(output);
                    if removed.files > 0 {
                        log::info!(
                            "Export resume removed {} bytes of unfinished output for {}",
                            removed.bytes,
                            output.display()
                        );
                    }
                }
                let empty = item.output.as_deref().and_then(empty_output);
                if let (Some(error), false) = (&empty, sheet) {
                    self.item_failed(id, item.index, error)?;
                    continue;
                }
                let finished = !separate_files
                    && empty.is_none()
                    && item.output.as_deref().is_some_and(Path::is_file);
                self.conn.execute(
                    "UPDATE items SET state=? WHERE job_id=? AND idx=?",
                    params![
                        if finished {
                            ItemState::Done
                        } else {
                            ItemState::Pending
                        }
                        .as_str(),
                        id,
                        item.index as i64
                    ],
                )?;
            }
            // A job whose every photo is published was finished; the quit
            // only came before its end was recorded.
            let job = self.job(id)?;
            // A proof sheet's photos are all rendered before the sheet itself
            // is written: that job stays interrupted, a resume writes the sheet.
            let complete = !sheet && job.total > 0 && job.done == job.total && job.failed == 0;
            self.set_state(
                id,
                if complete {
                    JobState::Done
                } else {
                    JobState::Interrupted
                },
            )?;
        }
        let mut interrupted = Vec::new();
        for id in &ids {
            let job = self.job(id)?;
            if job.state == JobState::Interrupted {
                interrupted.push(job);
            }
        }
        Ok(interrupted)
    }

    /// Queues the photos of a failed, cancelled or interrupted job that did
    /// not export, behind the other jobs. Returns how many. A photo whose
    /// planned output is an empty file stays failed until that file is gone
    /// (`empty_output`); with no other photo left the job is not queued.
    pub fn retry(&self, job: &str) -> Result<usize> {
        let current = self.job(job)?;
        ensure!(
            matches!(
                current.state,
                JobState::Failed | JobState::Cancelled | JobState::Interrupted
            ),
            "Only failed, cancelled or interrupted exports can be resumed"
        );
        let mut blocked = Vec::new();
        if !is_proof_sheet(&current) {
            for item in self.items(job)? {
                if item.state != ItemState::Done
                    && let Some(error) = item.output.as_deref().and_then(empty_output)
                {
                    blocked.push((item.index, error));
                }
            }
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut count = tx.execute(
            "UPDATE items SET state='pending', error=NULL, started_ms=NULL, finished_ms=NULL
             WHERE job_id=? AND state!='done'",
            [job],
        )?;
        for (index, error) in &blocked {
            self.item_failed(job, *index, error)?;
            count -= 1;
        }
        if count == 0 && !blocked.is_empty() {
            self.set_state(job, JobState::Failed)?;
            tx.commit()?;
            return Ok(0);
        }
        // To the back of the queue.
        tx.execute(
            "UPDATE jobs SET state='queued', error=NULL, seq=(SELECT max(seq)+1 FROM jobs) WHERE id=?",
            [job],
        )?;
        tx.commit()?;
        Ok(count)
    }

    /// Holds a waiting job: the queue passes it by until it is resumed.
    pub fn pause(&self, job: &str) -> Result<()> {
        let current = self.job(job)?;
        ensure!(
            current.state == JobState::Queued,
            "Only a waiting export is paused here"
        );
        self.set_state(job, JobState::Paused)
    }

    /// Queues a paused job again in its old place (before later exports).
    pub fn unpause(&self, job: &str) -> Result<()> {
        let current = self.job(job)?;
        ensure!(
            current.state == JobState::Paused,
            "Only a paused export is continued"
        );
        self.set_state(job, JobState::Queued)
    }

    /// Cancels a waiting, paused or interrupted job (one a quit cut short
    /// that is not to be resumed); its photos stay for a resume.
    pub fn cancel(&self, job: &str) -> Result<()> {
        let current = self.job(job)?;
        ensure!(
            matches!(
                current.state,
                JobState::Queued | JobState::Paused | JobState::Interrupted
            ),
            "Only a waiting, paused or interrupted export is cancelled here"
        );
        self.set_state(job, JobState::Cancelled)
    }

    /// Removes a job that is not running (finished ones, or ones not to resume).
    pub fn remove(&self, job: &str) -> Result<()> {
        let current = self.job(job)?;
        ensure!(
            current.state != JobState::Running,
            "A running export is cancelled, not removed"
        );
        self.conn.execute("DELETE FROM jobs WHERE id=?", [job])?;
        Ok(())
    }

    /// Removes finished jobs beyond the newest `keep`.
    pub fn prune_done(&self, keep: usize) -> Result<()> {
        self.prune_done_except(keep, &[])
    }

    /// Retains explicitly protected jobs in addition to the latest `keep`
    /// finished jobs. A pending handoff must not suspend ordinary history pruning.
    pub fn prune_done_except(&self, keep: usize, protected: &[String]) -> Result<()> {
        let ids = self.ids("SELECT id FROM jobs WHERE state='done' ORDER BY seq DESC")?;
        let tx = self.conn.unchecked_transaction()?;
        for id in ids.iter().filter(|id| !protected.contains(id)).skip(keep) {
            tx.execute("DELETE FROM jobs WHERE id=?", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Jobs in queue order, oldest first.
    pub fn jobs(&self) -> Result<Vec<Job>> {
        let ids = self.ids("SELECT id FROM jobs WHERE state!='pinning' ORDER BY seq")?;
        ids.iter().map(|id| self.job(id)).collect()
    }

    pub fn job(&self, id: &str) -> Result<Job> {
        let (label, state, request, created_at, error): (
            String,
            String,
            String,
            String,
            Option<String>,
        ) = self
            .conn
            .query_row(
                "SELECT label,state,request,created_at,error FROM jobs WHERE id=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?
            .with_context(|| format!("No export job {id}"))?;
        let (total, done, failed): (i64, i64, i64) = self.conn.query_row(
            "SELECT count(*), coalesce(sum(state='done'),0), coalesce(sum(state='failed'),0)
             FROM items WHERE job_id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let (skipped, replaced, kept_both): (i64, i64, i64) = self.conn.query_row(
            "SELECT coalesce(sum(outcome IN ('skippedExists','skippedUnchanged')),0),
               coalesce(sum(outcome='replaced'),0),
               coalesce(sum(outcome IN ('keptBoth','keptOriginal')),0)
             FROM items WHERE job_id=? AND state='done'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut q = self.conn.prepare_cached(
            "SELECT path, coalesce(error,'') FROM items WHERE job_id=? AND state='failed' ORDER BY idx",
        )?;
        let failures = q
            .query_map([id], |r| {
                Ok(Failure {
                    path: r.get(0)?,
                    error: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let state = JobState::parse(&state)?;
        let request = match serde_json::from_str(&request) {
            Ok(request) => request,
            // A malformed request can still appear in history with its failure reason.
            Err(_) if state == JobState::Failed => serde_json::Value::Null,
            Err(err) => return Err(err).context("Unreadable export request"),
        };
        Ok(Job {
            id: id.to_string(),
            label,
            state,
            request,
            created_at,
            total: total as usize,
            done: done as usize,
            failed: failed as usize,
            skipped: skipped as usize,
            replaced: replaced as usize,
            kept_both: kept_both as usize,
            failures,
            size_limit_misses: self.job_size_limit_misses(id)?,
            error,
        })
    }

    pub fn items(&self, job: &str) -> Result<Vec<Item>> {
        self.read_items(job, None)
    }

    /// One photo of a job.
    pub fn item(&self, job: &str, index: usize) -> Result<Item> {
        self.read_items(job, Some(index))?
            .pop()
            .with_context(|| format!("No photo {index} in export job {job}"))
    }

    /// The photos of `job` in order, or only photo `index`.
    fn read_items(&self, job: &str, index: Option<usize>) -> Result<Vec<Item>> {
        let mut q = self.conn.prepare_cached(
            "SELECT idx,path,state,output,error,attempts,started_ms,finished_ms,outcome,size_limit_miss
             FROM items WHERE job_id=?1 AND (?2 IS NULL OR idx=?2) ORDER BY idx",
        )?;
        let rows = q.query_map(params![job, index.map(|i| i as i64)], |r| {
            Ok((
                (
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ),
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?,
                (r.get::<_, Option<i64>>(6)?, r.get::<_, Option<i64>>(7)?),
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<String>>(9)?,
            ))
        })?;
        rows.map(|row| {
            let (
                (index, path, state),
                output,
                error,
                attempts,
                (started_ms, finished_ms),
                outcome,
                miss,
            ) = row?;
            let size_limit_misses = miss.as_deref().map(read_notices).unwrap_or_default();
            Ok(Item {
                index: index as usize,
                path,
                state: ItemState::parse(&state)?,
                output: output.map(PathBuf::from),
                error,
                attempts: attempts as u32,
                outcome: outcome
                    .as_deref()
                    .and_then(crate::existing_files::Outcome::parse),
                size_limit_misses,
                started_ms,
                finished_ms,
            })
        })
        .collect()
    }

    /// The size limit notices of `job`'s photos, in job order: the files they
    /// wrote above their limit, also of a photo that failed on a later file.
    fn job_size_limit_misses(&self, job: &str) -> Result<Vec<crate::size_limit::SizeLimitNotice>> {
        let mut q = self.conn.prepare_cached(
            "SELECT size_limit_miss FROM items
             WHERE job_id=? AND size_limit_miss IS NOT NULL ORDER BY idx",
        )?;
        let rows = q.query_map([job], |r| r.get::<_, String>(0))?;
        let mut notices = Vec::new();
        for json in rows {
            notices.extend(read_notices(&json?));
        }
        Ok(notices)
    }

    fn ids(&self, sql: &str) -> Result<Vec<String>> {
        let mut q = self.conn.prepare(sql)?;
        Ok(q.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn set_state(&self, id: &str, state: JobState) -> Result<()> {
        self.conn.execute(
            "UPDATE jobs SET state=? WHERE id=?",
            params![state.as_str(), id],
        )?;
        Ok(())
    }
}

/// What a run of a job starts with (`run_start`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RunStart {
    /// The photos it exports.
    pub pending: HashSet<usize>,
    /// How many an earlier run exported.
    pub already_done: usize,
    /// Why each photo it leaves out is not exported: failures of this run
    /// too, or it would end as complete with a photo missing.
    pub blocked: Vec<String>,
}

/// Sorts `items` for a run of `job`: every photo that is not done is
/// exported, but those `ExportQueue::retry` or `recover` left failed because
/// their planned output is an empty file (`empty_output`) are left out.
pub fn run_start(job: &Job, items: &[Item]) -> RunStart {
    let sheet = is_proof_sheet(job);
    let mut start = RunStart::default();
    for item in items {
        let blocked = (item.state == ItemState::Failed && !sheet)
            .then(|| item.output.as_deref().and_then(empty_output))
            .flatten();
        if item.state == ItemState::Done {
            start.already_done += 1;
        } else if let Some(error) = blocked {
            start.blocked.push(error);
        } else {
            start.pending.insert(item.index);
        }
    }
    start
}

/// A proof sheet's outputs are its own staged renders, not files the
/// photographer could see and remove.
fn is_proof_sheet(job: &Job) -> bool {
    job.request.get("proofSheet").is_some_and(|v| !v.is_null())
}

/// Why a photo is not exported again while its planned output is an empty
/// file. A crash can leave one (`rawtonic_fs::no_clobber`), but nothing
/// proves it is ours, so it is not removed. Planned again, "Skip" would
/// take it for the finished export and "Keep both" would write beside it.
fn empty_output(output: &Path) -> Option<String> {
    std::fs::symlink_metadata(output)
        .is_ok_and(|meta| meta.is_file() && meta.len() == 0)
        .then(|| {
            format!(
                "An empty file has this photo's name: {}. Delete it, then try again.",
                output.display()
            )
        })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn queue() -> (tempfile::TempDir, ExportQueue) {
        let dir = tempfile::tempdir().unwrap();
        let queue = ExportQueue::open(&dir.path().join("export-queue.sqlite")).unwrap();
        (dir, queue)
    }

    fn paths(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("/photos/{i}.RAF")).collect()
    }

    #[test]
    fn a_batch_is_queued_whole_or_not_at_all() {
        let (_dir, q) = queue();
        let (web, print) = (json!({"format":"jpg"}), json!({"format":"tiff"}));
        let failed = q.enqueue_all(&[("Web", &web, &paths(2)), ("Print", &print, &[])]);
        assert!(failed.is_err());
        assert!(
            q.jobs().unwrap().is_empty(),
            "no job of a failed batch stays queued"
        );
        let ids = q
            .enqueue_all(&[("Web", &web, &paths(2)), ("Print", &print, &paths(2))])
            .unwrap();
        let jobs = q.jobs().unwrap();
        assert_eq!(
            jobs.iter().map(|j| &j.id).collect::<Vec<_>>(),
            ids.iter().collect::<Vec<_>>()
        );
    }

    #[test]
    fn jobs_run_in_order_and_finish_by_their_photos() {
        let (_dir, q) = queue();
        let first = q
            .enqueue("Export 2", &json!({"format":"jpg"}), &paths(2))
            .unwrap();
        let second = q.enqueue("Export 1", &json!({}), &paths(1)).unwrap();
        let job = q.start_next().unwrap().unwrap();
        assert_eq!(job.id, first);
        assert_eq!(job.request["format"], "jpg");
        assert!(q.start_next().unwrap().is_some_and(|j| j.id == second));
        q.item_started(&first, 0, Path::new("/out/0.jpg")).unwrap();
        q.item_done(&first, 0).unwrap();
        q.item_started(&first, 1, Path::new("/out/1.jpg")).unwrap();
        q.item_failed(&first, 1, "decode failed").unwrap();
        let job = q.finish(&first, RunEnd::Completed).unwrap();
        assert_eq!(
            (job.state, job.done, job.failed, job.total),
            (JobState::Failed, 1, 1, 2)
        );
        assert_eq!(
            job.failures,
            vec![Failure {
                path: "/photos/1.RAF".to_string(),
                error: "decode failed".to_string()
            }]
        );
        let items = q.items(&first).unwrap();
        assert_eq!(items[1].error.as_deref(), Some("decode failed"));
        assert_eq!(items[1].attempts, 1);
        let one = q.item(&first, 1).unwrap();
        assert_eq!((one.index, one.path.as_str()), (1, "/photos/1.RAF"));
        assert!(q.item(&first, 2).is_err());
        q.item_done(&second, 0).unwrap();
        assert_eq!(
            q.finish(&second, RunEnd::Completed).unwrap().state,
            JobState::Done
        );
    }

    #[test]
    fn admission_failure_marks_the_batch_failed_and_starts_the_next_export() {
        let (_dir, q) = queue();
        let blocked = q.enqueue("Blocked", &json!({}), &paths(2)).unwrap();
        let next = q.enqueue("Next", &json!({}), &paths(1)).unwrap();
        q.item_done(&blocked, 0).unwrap();
        q.conn
            .execute_batch(
                "CREATE TRIGGER reject_start BEFORE UPDATE OF state ON jobs
                 WHEN OLD.label='Blocked' AND NEW.state='running'
                 BEGIN SELECT RAISE(ABORT, 'could not start blocked export'); END;",
            )
            .unwrap();

        assert_eq!(q.start_next().unwrap().unwrap().id, next);
        let failed = q.job(&blocked).unwrap();
        assert_eq!(
            (failed.state, failed.done, failed.failed),
            (JobState::Failed, 1, 1)
        );
        assert_eq!(failed.failures[0].path, "/photos/1.RAF");
        assert!(
            failed.failures[0]
                .error
                .contains("could not start blocked export")
        );
        assert_eq!(
            failed.error.as_deref(),
            Some(failed.failures[0].error.as_str())
        );
        q.item_done(&next, 0).unwrap();
        assert_eq!(
            q.finish(&next, RunEnd::Completed).unwrap().state,
            JobState::Done
        );
    }

    #[test]
    fn a_rolled_back_admission_leaves_the_whole_group_queued_for_retry() {
        let (_dir, q) = queue();
        let first = q.enqueue("First", &json!({}), &paths(1)).unwrap();
        let second = q.enqueue("Second", &json!({}), &paths(1)).unwrap();
        q.conn
            .execute_batch(
                "CREATE TRIGGER rollback_start BEFORE UPDATE OF state ON jobs
                 WHEN OLD.label='Second' AND NEW.state='running'
                 BEGIN SELECT RAISE(ROLLBACK, 'admission rolled back'); END;",
            )
            .unwrap();

        let error = q.start_next_with(|_, _| true).unwrap_err();
        for id in [&first, &second] {
            let job = q.job(id).unwrap();
            assert_eq!(job.state, JobState::Queued, "{job:?}");
            assert!(job.failures.is_empty());
            assert_eq!(q.item(id, 0).unwrap().state, ItemState::Pending);
        }
        assert!(
            error.to_string().contains("admission rolled back"),
            "{error:#}"
        );

        q.conn.execute_batch("DROP TRIGGER rollback_start").unwrap();
        let started = q.start_next_with(|_, _| true).unwrap();
        assert_eq!(
            started.iter().map(|j| &j.id).collect::<Vec<_>>(),
            [&first, &second]
        );
    }

    #[test]
    fn a_busy_queue_can_admit_the_same_job_when_the_writer_releases_its_lock() {
        let (dir, q) = queue();
        let id = q.enqueue("Waiting", &json!({}), &paths(1)).unwrap();
        q.conn.busy_timeout(Duration::ZERO).unwrap();
        let writer = Connection::open(dir.path().join("export-queue.sqlite")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();

        let error = q.start_next().unwrap_err();
        assert!(matches!(
            error.downcast_ref::<rusqlite::Error>(),
            Some(rusqlite::Error::SqliteFailure(code, _))
                if code.code == rusqlite::ErrorCode::DatabaseBusy
        ));
        let job = q.job(&id).unwrap();
        assert_eq!(job.state, JobState::Queued);
        assert!(job.failures.is_empty());
        assert_eq!(q.item(&id, 0).unwrap().state, ItemState::Pending);

        writer.execute_batch("ROLLBACK").unwrap();
        assert_eq!(q.start_next().unwrap().unwrap().id, id);
    }

    #[test]
    fn an_unreadable_export_request_fails_without_hiding_the_rest_of_the_queue() {
        let (_dir, q) = queue();
        let broken = q.enqueue("Unreadable", &json!({}), &paths(1)).unwrap();
        let next = q.enqueue("Next", &json!({}), &paths(1)).unwrap();
        q.conn
            .execute("UPDATE jobs SET request='{' WHERE id=?", [&broken])
            .unwrap();

        assert_eq!(q.start_next().unwrap().unwrap().id, next);
        let jobs = q.jobs().unwrap();
        assert_eq!(jobs[0].state, JobState::Failed);
        assert!(
            jobs[0].failures[0]
                .error
                .contains("Unreadable export request")
        );
        assert_eq!(jobs[1].state, JobState::Running);
    }

    #[test]
    fn jobs_right_behind_the_next_one_that_join_it_start_with_it() {
        let (_dir, q) = queue();
        let same = |a: &Job, b: &Job| a.request["photos"] == b.request["photos"];
        let web = q.enqueue("Web", &json!({"photos":"a"}), &paths(2)).unwrap();
        let print = q
            .enqueue("Print", &json!({"photos":"a"}), &paths(2))
            .unwrap();
        let other = q
            .enqueue("Other", &json!({"photos":"b"}), &paths(1))
            .unwrap();
        let later = q
            .enqueue("Later", &json!({"photos":"a"}), &paths(2))
            .unwrap();
        let group = q.start_next_with(same).unwrap();
        assert_eq!(
            group.iter().map(|j| &j.id).collect::<Vec<_>>(),
            vec![&web, &print],
            "a job behind another kind waits its turn"
        );
        assert!(group.iter().all(|j| j.state == JobState::Running));
        assert_eq!(q.job(&print).unwrap().state, JobState::Running);
        let ids = |g: Vec<Job>| g.into_iter().map(|j| j.id).collect::<Vec<_>>();
        assert_eq!(ids(q.start_next_with(same).unwrap()), vec![other]);
        assert_eq!(ids(q.start_next_with(same).unwrap()), vec![later]);
        assert!(q.start_next_with(same).unwrap().is_empty());
    }

    #[test]
    fn retry_requeues_only_what_did_not_export_at_the_back() {
        let (_dir, q) = queue();
        let job = q.enqueue("Export 3", &json!({}), &paths(3)).unwrap();
        q.start_next().unwrap();
        q.item_done(&job, 0).unwrap();
        q.item_failed(&job, 1, "x").unwrap();
        q.finish(&job, RunEnd::Completed).unwrap();
        let other = q.enqueue("Other", &json!({}), &paths(1)).unwrap();
        assert_eq!(q.job(&job).unwrap().failures.len(), 1);
        assert_eq!(q.retry(&job).unwrap(), 2);
        assert!(q.job(&job).unwrap().failures.is_empty());
        let order: Vec<String> = q.jobs().unwrap().into_iter().map(|j| j.id).collect();
        assert_eq!(order, vec![other.clone(), job.clone()]);
        assert_eq!(q.start_next().unwrap().unwrap().id, other);
        let items = q.items(&job).unwrap();
        assert_eq!(
            items.iter().map(|i| i.state).collect::<Vec<_>>(),
            vec![ItemState::Done, ItemState::Pending, ItemState::Pending]
        );
        assert!(q.retry(&other).is_err(), "a running job is not retried");
    }

    #[test]
    fn a_cancelled_job_keeps_its_unfinished_photos_for_a_resume() {
        let (_dir, q) = queue();
        let job = q.enqueue("Export 2", &json!({}), &paths(2)).unwrap();
        q.start_next().unwrap();
        q.item_started(&job, 0, Path::new("/out/0.jpg")).unwrap();
        let done = q.finish(&job, RunEnd::Cancelled).unwrap();
        assert_eq!(done.state, JobState::Cancelled);
        assert_eq!(q.items(&job).unwrap()[0].state, ItemState::Pending);
        assert_eq!(q.retry(&job).unwrap(), 2);
    }

    #[test]
    fn recovery_finds_published_outputs_and_interrupts_the_rest() {
        let (dir, q) = queue();
        let job = q.enqueue("Export 3", &json!({}), &paths(3)).unwrap();
        q.start_next().unwrap();
        // Photo 0 was published before the crash, photo 1 was rendering.
        let published = dir.path().join("0.jpg");
        std::fs::write(&published, "jpeg").unwrap();
        q.item_started(&job, 0, &published).unwrap();
        q.item_started(&job, 1, &dir.path().join("1.jpg")).unwrap();
        drop(q);
        let q = ExportQueue::open(&dir.path().join("export-queue.sqlite")).unwrap();
        let interrupted = q.recover().unwrap();
        assert_eq!(interrupted.len(), 1);
        assert_eq!(interrupted[0].state, JobState::Interrupted);
        assert_eq!(interrupted[0].done, 1);
        let states: Vec<_> = q.items(&job).unwrap().iter().map(|i| i.state).collect();
        assert_eq!(
            states,
            vec![ItemState::Done, ItemState::Pending, ItemState::Pending]
        );
        assert!(q.recover().unwrap().is_empty(), "recovery runs once");
        assert_eq!(q.retry(&job).unwrap(), 2);
    }

    #[test]
    fn skipped_replaced_and_kept_photos_are_counted_and_a_new_attempt_forgets_them() {
        use crate::existing_files::Outcome;
        let (dir, q) = queue();
        let job = q.enqueue("Export 4", &json!({}), &paths(4)).unwrap();
        q.start_next().unwrap();
        let file = |i: usize| dir.path().join(format!("{i}.jpg"));
        for (index, outcome) in [
            (0, Some(Outcome::SkippedExists)),
            (1, Some(Outcome::SkippedUnchanged)),
            (2, Some(Outcome::Replaced)),
            (3, None),
        ] {
            q.item_began(&job, index).unwrap();
            if let Some(outcome) = outcome {
                q.item_outcome(&job, index, outcome, &file(index)).unwrap();
            } else {
                q.item_started(&job, index, &file(index)).unwrap();
            }
            q.item_done(&job, index).unwrap();
        }
        let counted = q.job(&job).unwrap();
        assert_eq!(
            (
                counted.done,
                counted.skipped,
                counted.replaced,
                counted.kept_both
            ),
            (4, 2, 1, 0)
        );
        let items = q.items(&job).unwrap();
        assert_eq!(items[1].outcome, Some(Outcome::SkippedUnchanged));
        assert_eq!(items[1].output.as_deref(), Some(file(1).as_path()));
        assert_eq!(items[3].outcome, None);
        q.item_began(&job, 0).unwrap();
        assert_eq!(q.item(&job, 0).unwrap().outcome, None);
    }

    #[test]
    fn missed_size_limits_are_kept_per_file_and_a_new_attempt_forgets_them() {
        use crate::size_limit::SizeLimitMiss;
        let (dir, q) = queue();
        let job = q.enqueue("Export 2", &json!({}), &paths(2)).unwrap();
        q.start_next().unwrap();
        for index in 0..2 {
            q.item_began(&job, index).unwrap();
            q.item_started(&job, index, &dir.path().join(format!("{index}.jpg")))
                .unwrap();
        }
        let miss = |bytes| SizeLimitMiss {
            limit_bytes: 1000,
            bytes,
        };
        let main = dir.path().join("1.jpg");
        let mask = dir.path().join("1_mask.jpg");
        // The main file and a mask file of one photo each keep their notice.
        q.item_size_limit_miss(&job, 1, miss(4321).for_file(&main))
            .unwrap();
        q.item_size_limit_miss(&job, 1, miss(2222).for_file(&mask))
            .unwrap();
        // The same file again (a retry's) replaces its notice.
        q.item_size_limit_miss(&job, 1, miss(4000).for_file(&main))
            .unwrap();
        q.item_done(&job, 1).unwrap();
        assert!(q.item(&job, 0).unwrap().size_limit_misses.is_empty());
        let kept = q.item(&job, 1).unwrap().size_limit_misses;
        assert_eq!(
            kept,
            vec![miss(2222).for_file(&mask), miss(4000).for_file(&main)]
        );
        // The job lists them for the interface, also those a photo wrote
        // before it failed on a later file.
        assert_eq!(q.job(&job).unwrap().size_limit_misses, kept);
        q.item_size_limit_miss(&job, 0, miss(9000).for_file(&dir.path().join("0.jpg")))
            .unwrap();
        q.item_failed(&job, 0, "disk full").unwrap();
        assert_eq!(q.job(&job).unwrap().size_limit_misses.len(), 3);
        q.item_began(&job, 0).unwrap();
        q.item_began(&job, 1).unwrap();
        assert!(q.item(&job, 1).unwrap().size_limit_misses.is_empty());
        assert!(q.job(&job).unwrap().size_limit_misses.is_empty());
    }

    /// What a crash can leave on a volume without an exclusive rename: the
    /// name claimed, the file not there yet. The photo is neither taken for
    /// exported nor handed to the planner, which would skip or number it.
    #[test]
    fn an_empty_output_a_crash_left_is_reported_until_it_is_gone() {
        let (dir, q) = queue();
        let job = q.enqueue("Export 1", &json!({}), &paths(2)).unwrap();
        q.start_next().unwrap();
        let claimed = dir.path().join("0.jpg");
        std::fs::write(&claimed, "").unwrap();
        q.item_started(&job, 0, &claimed).unwrap();
        drop(q);
        let q = ExportQueue::open(&dir.path().join("export-queue.sqlite")).unwrap();
        assert_eq!(q.recover().unwrap().len(), 1);
        let reported = |q: &ExportQueue| {
            let item = q.item(&job, 0).unwrap();
            assert_eq!(item.state, ItemState::Failed);
            assert!(item.error.unwrap().contains("0.jpg"));
            assert_eq!(std::fs::read(&claimed).unwrap(), b"", "left alone");
        };
        reported(&q);

        // Try again exports the other photo; the job does not end as done.
        assert_eq!(q.retry(&job).unwrap(), 1);
        reported(&q);
        let started = q.start_next().unwrap().unwrap();
        assert_eq!(started.id, job);
        let start = run_start(&started, &q.items(&job).unwrap());
        assert_eq!(
            start.pending,
            HashSet::from([1]),
            "the runner never plans the photo of the empty file"
        );
        assert_eq!(start.already_done, 0, "it is not exported either");
        assert_eq!(start.blocked.len(), 1);
        assert!(start.blocked[0].contains("0.jpg"));
        q.item_began(&job, 1).unwrap();
        q.item_done(&job, 1).unwrap();
        let ended = q.finish(&job, RunEnd::Completed).unwrap();
        assert_eq!((ended.state, ended.done), (JobState::Failed, 1));

        // Only the empty one left: nothing to run.
        assert_eq!(q.retry(&job).unwrap(), 0);
        reported(&q);
        assert_eq!(q.job(&job).unwrap().state, JobState::Failed);
        assert!(q.start_next().unwrap().is_none());

        // Deleted: the photo is exported under its planned name.
        std::fs::remove_file(&claimed).unwrap();
        assert_eq!(q.retry(&job).unwrap(), 1);
        assert_eq!(q.item(&job, 0).unwrap().state, ItemState::Pending);
        let started = q.start_next().unwrap().unwrap();
        assert_eq!(
            run_start(&started, &q.items(&job).unwrap()),
            RunStart {
                pending: HashSet::from([0]),
                already_done: 1,
                blocked: Vec::new(),
            }
        );
    }

    #[test]
    fn recovery_ends_a_job_whose_every_output_exists_as_done() {
        let (dir, q) = queue();
        let job = q.enqueue("Export 1", &json!({}), &paths(1)).unwrap();
        q.start_next().unwrap();
        let published = dir.path().join("0.tif");
        std::fs::write(&published, "tiff").unwrap();
        q.item_started(&job, 0, &published).unwrap();
        drop(q);
        let q = ExportQueue::open(&dir.path().join("export-queue.sqlite")).unwrap();
        assert!(q.recover().unwrap().is_empty(), "nothing was interrupted");
        let job = q.job(&job).unwrap();
        assert_eq!(job.state, JobState::Done);
        assert_eq!((job.done, job.total), (1, 1));
        assert!(q.retry(&job.id).is_err(), "a finished job is not resumed");
    }

    #[test]
    fn recovery_keeps_a_proof_sheet_whose_renders_are_done_resumable() {
        let (dir, q) = queue();
        let request = json!({ "proofSheet": { "columns": 3 } });
        let job = q.enqueue("Proof sheet", &request, &paths(1)).unwrap();
        q.start_next().unwrap();
        let staged = dir.path().join("staged.jpg");
        std::fs::write(&staged, "jpeg").unwrap();
        q.item_started(&job, 0, &staged).unwrap();
        drop(q);
        let q = ExportQueue::open(&dir.path().join("export-queue.sqlite")).unwrap();
        let interrupted = q.recover().unwrap();
        assert_eq!(interrupted.len(), 1, "the sheet is not written yet");
        assert_eq!(interrupted[0].state, JobState::Interrupted);
        q.retry(&job).unwrap();
    }

    #[test]
    fn version_six_receipts_grant_no_replacement() {
        let (dir, q) = queue();
        let job = q.enqueue("Old", &json!({}), &paths(1)).unwrap();
        let path = dir.path().join("photo.png");
        q.note_part(
            &job,
            0,
            &path,
            &path,
            crate::existing_files::Outcome::Replaced,
            &path,
            "receipt",
        )
        .unwrap();
        q.conn
            .execute_batch("ALTER TABLE output_parts DROP COLUMN previous; PRAGMA user_version=6;")
            .unwrap();
        drop(q);
        let q = ExportQueue::open(&dir.path().join("export-queue.sqlite")).unwrap();
        let prior = q.partial_export(&job, 0).unwrap().unwrap();
        assert!(prior.previous.is_none());
        assert_eq!(prior.files[&path], "receipt");
    }

    #[test]
    fn one_mask_receipt_keeps_the_whole_family_on_retry() {
        use crate::existing_files::Outcome;
        let (dir, q) = queue();
        let job = q
            .enqueue(
                "Masks",
                &json!({"exportSettings":{"exportMasks":true}}),
                &paths(1),
            )
            .unwrap();
        let main = dir.path().join("photo.tif");
        let mask = dir.path().join("photo_mask_0_alpha.png");
        let family = [main.clone(), mask.clone()];
        let plan = || {
            q.plan_family(&job, 0, &family, &main, Outcome::Written, None)
                .unwrap()
        };
        plan();
        let digest = rawtonic_fs::sha256_hex(b"alpha");
        q.note_part(&job, 0, &main, &main, Outcome::Written, &mask, &digest)
            .unwrap();
        plan();
        let prior = q.partial_export(&job, 0).unwrap().unwrap();
        assert_eq!(prior.output, main);
        assert_eq!(prior.files[&mask], digest);
        assert_eq!(prior.files[&main], "");
    }

    #[test]
    fn recovery_cleans_recorded_masks_only() {
        let (dir, q) = queue();
        let main = dir.path().join("0.png");
        let job = q
            .enqueue(
                "Masks",
                &json!({"exportSettings":{"exportMasks":true}}),
                &paths(1),
            )
            .unwrap();
        q.start_next().unwrap();
        q.item_started(&job, 0, &main).unwrap();
        let temp = |path: &Path| rawtonic_fs::temp::file_for(path).unwrap().keep().unwrap().1;
        let image = dir.path().join("0_mask_0_image.png");
        let alpha = dir.path().join("0_mask_0_alpha.png");
        let leftovers = [temp(&image), temp(&alpha)];
        let other = temp(&dir.path().join("0_mask_1_alpha.png"));
        let similar = temp(&dir.path().join("0_mask_0_alpha.png-other"));
        q.plan_family(
            &job,
            0,
            &[main.clone(), image.clone(), alpha],
            &main,
            crate::existing_files::Outcome::Written,
            None,
        )
        .unwrap();
        q.note_part(
            &job,
            0,
            &main,
            &main,
            crate::existing_files::Outcome::Written,
            &image,
            "digest",
        )
        .unwrap();
        q.recover().unwrap();
        assert!(leftovers.iter().all(|path| !path.exists()));
        assert!(other.exists() && similar.exists());
    }

    #[test]
    fn recovery_removes_the_temporary_file_of_a_photo_cut_off_mid_write() {
        let (dir, q) = queue();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let job = q.enqueue("Export 1", &json!({}), &paths(1)).unwrap();
        q.start_next().unwrap();
        q.item_started(&job, 0, &out.join("0.jpg")).unwrap();
        // What `write_new_output` leaves when the app is killed before publishing.
        let left = rawtonic_fs::temp::file_for(&out.join("0.jpg"))
            .unwrap()
            .keep()
            .unwrap()
            .1;
        let other = out.join("someone-else.jpg");
        std::fs::write(&other, "jpeg").unwrap();
        let others_temp = rawtonic_fs::temp::file_for(&other)
            .unwrap()
            .keep()
            .unwrap()
            .1;
        drop(q);
        let q = ExportQueue::open(&dir.path().join("export-queue.sqlite")).unwrap();
        q.recover().unwrap();
        assert!(!left.exists(), "the leftover is gone");
        assert!(
            other.exists() && others_temp.exists(),
            "nothing else in the folder is touched"
        );
    }

    #[test]
    fn running_jobs_cannot_be_removed_and_old_finished_ones_are_pruned() {
        let (_dir, q) = queue();
        let mut done = Vec::new();
        for _ in 0..3 {
            let id = q.enqueue("Export", &json!({}), &paths(1)).unwrap();
            q.start_next().unwrap();
            q.item_done(&id, 0).unwrap();
            q.finish(&id, RunEnd::Completed).unwrap();
            done.push(id);
        }
        let running = q.enqueue("Export", &json!({}), &paths(1)).unwrap();
        q.start_next().unwrap();
        assert!(q.remove(&running).is_err());
        q.prune_done(1).unwrap();
        let left: Vec<String> = q.jobs().unwrap().into_iter().map(|j| j.id).collect();
        assert_eq!(left, vec![done[2].clone(), running]);
        q.remove(&done[2]).unwrap();
        assert_eq!(q.jobs().unwrap().len(), 1);
    }

    #[test]
    fn a_paused_job_is_passed_by_and_resumes_in_its_place() {
        let (_dir, q) = queue();
        let first = q.enqueue("Export 3", &json!({}), &paths(3)).unwrap();
        let waiting = q.enqueue("Export 1", &json!({}), &paths(1)).unwrap();
        q.start_next().unwrap();
        q.item_started(&first, 0, Path::new("/out/0.jpg")).unwrap();
        q.item_done(&first, 0).unwrap();
        q.item_started(&first, 1, Path::new("/out/1.jpg")).unwrap();
        let paused = q.finish(&first, RunEnd::Paused).unwrap();
        assert_eq!((paused.state, paused.done), (JobState::Paused, 1));
        assert_eq!(q.items(&first).unwrap()[1].state, ItemState::Pending);
        assert!(
            q.retry(&first).is_err(),
            "a paused job is continued, not retried"
        );
        // The queue goes on with the next job; a later export queues behind.
        assert_eq!(q.start_next().unwrap().unwrap().id, waiting);
        q.item_done(&waiting, 0).unwrap();
        q.finish(&waiting, RunEnd::Completed).unwrap();
        assert!(q.start_next().unwrap().is_none());
        let later = q.enqueue("Later", &json!({}), &paths(1)).unwrap();
        q.unpause(&first).unwrap();
        assert_eq!(q.start_next().unwrap().unwrap().id, first);
        assert!(q.unpause(&later).is_err());
    }

    #[test]
    fn pausing_after_the_last_photo_finishes_the_job() {
        let (_dir, q) = queue();
        let job = q.enqueue("Export 1", &json!({}), &paths(1)).unwrap();
        q.start_next().unwrap();
        q.item_done(&job, 0).unwrap();
        assert_eq!(
            q.finish(&job, RunEnd::Paused).unwrap().state,
            JobState::Done
        );
    }

    #[test]
    fn waiting_jobs_can_be_paused_or_cancelled_but_not_running_ones() {
        let (_dir, q) = queue();
        let running = q.enqueue("A", &json!({}), &paths(1)).unwrap();
        let waiting = q.enqueue("B", &json!({}), &paths(2)).unwrap();
        q.start_next().unwrap();
        assert!(q.pause(&running).is_err());
        assert!(q.cancel(&running).is_err());
        q.pause(&waiting).unwrap();
        assert_eq!(q.job(&waiting).unwrap().state, JobState::Paused);
        q.cancel(&waiting).unwrap();
        assert_eq!(q.job(&waiting).unwrap().state, JobState::Cancelled);
        assert_eq!(q.retry(&waiting).unwrap(), 2);
    }

    #[test]
    fn photos_record_when_their_last_attempt_ran() {
        let (_dir, q) = queue();
        let job = q.enqueue("Export 2", &json!({}), &paths(2)).unwrap();
        q.start_next().unwrap();
        q.item_started(&job, 0, Path::new("/out/0.jpg")).unwrap();
        q.item_done(&job, 0).unwrap();
        q.item_started(&job, 1, Path::new("/out/1.jpg")).unwrap();
        let items = q.items(&job).unwrap();
        let (start, end) = (items[0].started_ms.unwrap(), items[0].finished_ms.unwrap());
        assert!(start > 0 && end >= start);
        assert!(items[1].started_ms.is_some() && items[1].finished_ms.is_none());
        q.finish(&job, RunEnd::Cancelled).unwrap();
        assert_eq!(q.items(&job).unwrap()[1].started_ms, None);
    }

    #[test]
    fn an_attempt_is_timed_from_its_beginning_and_counted_once() {
        let (_dir, q) = queue();
        let job = q.enqueue("Export 2", &json!({}), &paths(2)).unwrap();
        q.start_next().unwrap();
        q.item_began(&job, 0).unwrap();
        let began = q.item(&job, 0).unwrap();
        assert_eq!(
            (began.state, began.attempts, began.output),
            (ItemState::Running, 1, None)
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        q.item_started(&job, 0, Path::new("/out/0.jpg")).unwrap();
        let planned = q.item(&job, 0).unwrap();
        assert_eq!(
            (planned.attempts, planned.started_ms),
            (1, began.started_ms)
        );
        assert_eq!(planned.output.as_deref(), Some(Path::new("/out/0.jpg")));
        // Without a beginning, planning begins the attempt.
        q.item_started(&job, 1, Path::new("/out/1.jpg")).unwrap();
        assert_eq!(q.item(&job, 1).unwrap().attempts, 1);
        q.item_failed(&job, 0, "x").unwrap();
        q.item_done(&job, 1).unwrap();
        q.finish(&job, RunEnd::Completed).unwrap();
        q.retry(&job).unwrap();
        let retried = q.item(&job, 0).unwrap();
        assert_eq!((retried.started_ms, retried.finished_ms), (None, None));
        assert!(
            q.item(&job, 1).unwrap().finished_ms.is_some(),
            "a done photo keeps its time"
        );
    }

    #[test]
    fn each_photo_keeps_its_snapshot_until_it_is_exported() {
        let (_dir, q) = queue();
        let photos = paths(2);
        let snapshots = ["{\"exposure\":1}".to_string(), "{\"exposure\":2}".into()];
        let job = q.stage_all(&[("Web", &photos)]).unwrap().remove(0);
        q.stage_snapshots(&job, 0, &snapshots[..1]).unwrap();
        assert!(
            q.commit_staged(&[(&job, &json!({"format": "jpg"}))])
                .is_err(),
            "every photo needs its snapshot"
        );
        assert!(
            q.stage_snapshots(&job, 2, &snapshots[..1]).is_err(),
            "no photo 2"
        );
        q.stage_snapshots(&job, 1, &snapshots[1..]).unwrap();
        q.commit_staged(&[(&job, &json!({"format": "jpg"}))])
            .unwrap();
        assert_eq!(q.job(&job).unwrap().request["format"], "jpg");
        assert_eq!(
            q.item_snapshot(&job, 1).unwrap(),
            Some(snapshots[1].clone())
        );
        q.item_failed(&job, 1, "offline").unwrap();
        q.item_done(&job, 0).unwrap();
        assert_eq!(q.item_snapshot(&job, 0).unwrap(), None, "exported: dropped");
        // A failed photo is retried with what it was queued with.
        q.finish(&job, RunEnd::Completed).unwrap();
        assert_eq!(q.retry(&job).unwrap(), 1);
        assert_eq!(
            q.item_snapshot(&job, 1).unwrap(),
            Some(snapshots[1].clone())
        );
        assert!(
            !serde_json::to_string(&q.items(&job).unwrap())
                .unwrap()
                .contains("exposure"),
            "not sent to the interface"
        );
    }

    #[test]
    fn jobs_being_queued_are_neither_listed_nor_run_and_go_with_a_restart() {
        let (dir, q) = queue();
        let photos = paths(1);
        let ids = q
            .stage_all(&[("Web", &photos), ("Print", &photos)])
            .unwrap();
        for id in &ids {
            q.stage_snapshots(id, 0, &["{}".to_string()]).unwrap();
        }
        assert!(q.jobs().unwrap().is_empty());
        assert!(q.start_next().unwrap().is_none());
        // All of them are queued at once, or none.
        assert!(
            q.commit_staged(&[(&ids[0], &json!({})), ("missing", &json!({}))])
                .is_err()
        );
        assert!(q.jobs().unwrap().is_empty(), "none of them");
        let discarded = q.stage_all(&[("Gone", &photos)]).unwrap();
        q.discard_staged(&discarded).unwrap();
        assert!(q.job(&discarded[0]).is_err());
        q.commit_staged(&[(&ids[0], &json!({})), (&ids[1], &json!({}))])
            .unwrap();
        assert_eq!(q.jobs().unwrap().len(), 2);
        // Cut short by a quit while being queued: dropped at the start.
        let cut = q.stage_all(&[("Cut", &photos)]).unwrap().remove(0);
        drop(q);
        let q = ExportQueue::open(&dir.path().join("export-queue.sqlite")).unwrap();
        q.recover().unwrap();
        assert!(q.job(&cut).is_err());
        assert_eq!(q.jobs().unwrap().len(), 2);
    }

    #[test]
    fn a_version_1_queue_is_upgraded_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export-queue.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE jobs(seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE,
                   label TEXT NOT NULL, state TEXT NOT NULL, request TEXT NOT NULL,
                   created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
                 CREATE TABLE items(job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                   idx INTEGER NOT NULL, path TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'pending',
                   output TEXT, error TEXT, attempts INTEGER NOT NULL DEFAULT 0,
                   PRIMARY KEY(job_id, idx));
                 INSERT INTO jobs(id,label,state,request) VALUES('j','Old','failed','{}');
                 INSERT INTO items(job_id,idx,path,state,output,error,attempts)
                   VALUES('j',0,'/a.RAF','failed','/out/a.jpg','decode failed',1);
                 PRAGMA user_version=1;",
            )
            .unwrap();
        }
        let q = ExportQueue::open(&path).unwrap();
        assert_eq!(q.job("j").unwrap().error, None);
        let item = &q.items("j").unwrap()[0];
        assert_eq!(q.item_snapshot("j", 0).unwrap(), None, "queued without one");
        assert_eq!(item.error.as_deref(), Some("decode failed"));
        assert_eq!((item.started_ms, item.finished_ms), (None, None));
        assert_eq!(q.retry("j").unwrap(), 1);
        drop(q);
        // Opening again neither fails nor alters it.
        let q = ExportQueue::open(&path).unwrap();
        assert_eq!(q.job("j").unwrap().state, JobState::Queued);
    }

    #[test]
    fn recover_keeps_interrupted_export_masks_job_pending_when_masks_are_not_done() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export-queue.sqlite");
        let main_output = dir.path().join("IMG_0001_edited.jpg");
        let q = ExportQueue::open(&path).unwrap();
        let request = json!({
            "exportSettings": {
                "exportMasks": true
            }
        });
        let job_id = q
            .enqueue(
                "Export with masks",
                &request,
                &["/photos/IMG_0001.ARW".into()],
            )
            .unwrap();
        let next = q.start_next().unwrap().unwrap();
        assert_eq!(next.id, job_id);
        q.item_started(&job_id, 0, &main_output).unwrap();
        // Simulate crash after publishing the main output file, before
        // export_masks_for_image writes the mask files and before item_done.
        std::fs::write(&main_output, b"rendered jpeg bytes").unwrap();
        drop(q);

        let q = ExportQueue::open(&path).unwrap();
        let interrupted = q.recover().unwrap();
        let job = q.job(&job_id).unwrap();
        let items = q.items(&job_id).unwrap();
        assert_eq!(
            interrupted.len(),
            1,
            "exportMasks job interrupted before masks finished must stay interrupted, got job state {:?} and item state {:?}",
            job.state,
            items[0].state
        );
        assert_eq!(job.state, JobState::Interrupted);
        assert_eq!(items[0].state, ItemState::Pending);
    }
}
