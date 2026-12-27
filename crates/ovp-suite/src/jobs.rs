//! P4 SUITE-001: Budgeted external/local job ledger strictly matching `job-intent.schema.json`,
//! with content-addressed idempotency keys preventing duplicate spend and explicit egress gates.

use chrono::Utc;
use ovp_format::{digest_serialize, is_valid_hash, is_valid_id, ErrorCode, OvpError, OvpResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Strict 1:1 Rust model of `OVP-Developer-Kit-v4/schemas/job-intent.schema.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobIntent {
    pub provider_id: String,
    pub action: String,
    pub inputs: Vec<JobInputRef>,
    pub settings: BTreeMap<String, Value>,
    pub revision: i64,
    pub max_cost_micros: i64,
    pub currency: JobCurrency,
    pub egress: JobEgress,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobInputRef {
    pub asset_id: String,
    pub hash: String,
    pub stream_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobCurrency {
    USD,
    EUR,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobEgress {
    Local,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    PendingApproval,
    Queued,
    CancelRequested,
    Interrupted,
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobRecord {
    pub job_id: String,
    pub idempotency_key: String,
    pub intent: JobIntent,
    pub state: JobState,
    pub estimated_cost_micros: i64,
    pub actual_cost_micros: i64,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub authorization_expiry: Option<i64>,
    pub output_uri: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LedgerFile {
    total_spent_micros: i64,
    project_budget_cap_micros: i64,
    allow_remote_egress: bool,
    jobs: BTreeMap<String, JobRecord>,
    by_idempotency: BTreeMap<String, String>,
}

pub fn validate_job_intent(intent: &JobIntent) -> OvpResult<()> {
    if !is_valid_id(&intent.provider_id)
        || !intent.action.contains('.')
        || intent.revision < 0
        || intent.max_cost_micros < 0
    {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "invalid job-intent fields",
        ));
    }
    for inp in &intent.inputs {
        if !is_valid_id(&inp.asset_id) || !is_valid_id(&inp.stream_id) || !is_valid_hash(&inp.hash)
        {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "invalid job-intent input ref",
            ));
        }
    }
    Ok(())
}

pub struct JobLedger {
    local_leases: std::collections::HashMap<String, fs::File>,
    path: PathBuf,
    data: LedgerFile,
}

fn file_error(e: impl std::fmt::Display) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}
fn denied(reason: &str) -> OvpError {
    OvpError::new(ErrorCode::PermissionDenied, reason)
}

impl JobRecord {
    pub fn mcp_status(&self) -> Value {
        let state = match self.state {
            JobState::PendingApproval | JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::Completed => "succeeded",
            JobState::Failed => "failed",
            JobState::CancelRequested => "cancel_requested",
            JobState::Cancelled => "cancelled",
            JobState::Interrupted => "interrupted",
        };
        let ids: Vec<_> = self
            .output_uri
            .as_ref()
            .map(|_| format!("out_{}", self.idempotency_key))
            .into_iter()
            .collect();
        serde_json::json!({"state":state,"jobId":self.job_id,"artifactIds":ids})
    }
    pub fn ready_for_review(&self, revision: i64) -> bool {
        self.state == JobState::Completed
            && self.output_uri.is_some()
            && self.intent.revision == revision
    }
}

impl LedgerFile {
    fn reserved(&self) -> OvpResult<i64> {
        self.jobs
            .values()
            .filter(|r| {
                matches!(
                    r.state,
                    JobState::Running
                        | JobState::Queued
                        | JobState::CancelRequested
                        | JobState::Interrupted
                        | JobState::PendingApproval
                )
            })
            .try_fold(self.total_spent_micros, |sum, r| {
                sum.checked_add(r.estimated_cost_micros)
                    .ok_or_else(|| denied("job budget overflow"))
            })
    }
    fn job(&mut self, id: &str) -> OvpResult<&mut JobRecord> {
        self.jobs
            .get_mut(id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, id))
    }
}

impl JobLedger {
    pub fn open(project_dir: &Path, default_budget_cap_micros: i64) -> OvpResult<Self> {
        let path = ovp_session::journal_path(project_dir)?.with_file_name("jobs.json");
        let mut ledger = Self {
            local_leases: Default::default(),
            path,
            data: LedgerFile {
                project_budget_cap_micros: default_budget_cap_micros.max(0),
                ..Default::default()
            },
        };
        if ledger.path.is_file() {
            ledger.data = ledger.read()?;
        } else {
            // Preserve legacy accounting on first adoption, never carry egress authority.
            let old = project_dir.join(".ovp-local/jobs/ledger.json");
            if old.is_file()
                && old
                    .canonicalize()
                    .map_err(file_error)?
                    .starts_with(project_dir.canonicalize().map_err(file_error)?)
            {
                let mut prior: LedgerFile =
                    serde_json::from_slice(&fs::read(old).map_err(file_error)?)
                        .map_err(file_error)?;
                prior.allow_remote_egress = false;
                prior.project_budget_cap_micros = prior
                    .project_budget_cap_micros
                    .min(default_budget_cap_micros);
                if prior.total_spent_micros < 0
                    || prior
                        .jobs
                        .values()
                        .any(|r| r.actual_cost_micros < 0 || r.estimated_cost_micros < 0)
                {
                    return Err(denied("invalid legacy ledger amounts"));
                }
                for rec in prior.jobs.values_mut() {
                    if matches!(rec.state, JobState::Running | JobState::Queued) {
                        rec.state = JobState::Interrupted;
                    }
                }
                ledger.data = prior;
            }
            ledger.update(|_| Ok(()))?;
        }
        Ok(ledger)
    }
    fn read(&self) -> OvpResult<LedgerFile> {
        serde_json::from_slice(&fs::read(&self.path).map_err(file_error)?).map_err(file_error)
    }
    fn update<T>(&mut self, f: impl FnOnce(&mut LedgerFile) -> OvpResult<T>) -> OvpResult<T> {
        // The lock is on a stable sibling, not the file atomically replaced below.
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_extension("lock"))
            .map_err(file_error)?;
        lock.lock().map_err(file_error)?;
        let mut next = if self.path.try_exists().map_err(file_error)? {
            self.read()?
        } else {
            self.data.clone()
        };
        let value = f(&mut next)?;
        let mut tmp =
            tempfile::NamedTempFile::new_in(self.path.parent().unwrap()).map_err(file_error)?;
        serde_json::to_writer(tmp.as_file_mut(), &next).map_err(file_error)?;
        tmp.as_file().sync_all().map_err(file_error)?;
        tmp.persist(&self.path).map_err(file_error)?;
        #[cfg(unix)]
        fs::File::open(self.path.parent().unwrap())
            .and_then(|d| d.sync_all())
            .map_err(file_error)?;
        self.data = next;
        Ok(value)
    }
    pub fn set_policy(&mut self, cap: i64, allow: bool) -> OvpResult<()> {
        self.update(|data| {
            if cap < 0 {
                return Err(denied("negative budget"));
            }
            data.project_budget_cap_micros = cap;
            data.allow_remote_egress = allow;
            Ok(())
        })
    }
    pub fn list(&self) -> Vec<JobRecord> {
        self.data.jobs.values().cloned().collect()
    }
    pub fn total_spent_micros(&self) -> i64 {
        self.data.total_spent_micros
    }
    pub fn submit(&mut self, intent: JobIntent, estimate: i64) -> OvpResult<(JobRecord, bool)> {
        validate_job_intent(&intent)?;
        let key = digest_serialize(&intent)?;
        let local = intent.egress == JobEgress::Local && estimate == 0;
        let lease = if local {
            let file = fs::File::options()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(self.path.with_file_name(format!("job-{key}.lock")))
                .map_err(file_error)?;
            match file.try_lock() {
                Ok(()) => Some(file),
                Err(std::fs::TryLockError::WouldBlock) => None,
                Err(e) => return Err(file_error(e)),
            }
        } else {
            None
        };
        let result = self.update(|data| {
            if let Some(r) = data
                .by_idempotency
                .get(&key)
                .and_then(|id| data.jobs.get(id))
            {
                let retryable = lease.is_some()
                    && r.estimated_cost_micros == 0
                    && r.actual_cost_micros == 0
                    && matches!(
                        r.state,
                        JobState::Failed | JobState::Interrupted | JobState::Running
                    );
                if !retryable {
                    return Ok((r.clone(), true));
                }
            } else if local && lease.is_none() {
                return Err(denied("local job is already starting"));
            }
            if intent.egress == JobEgress::Remote && !data.allow_remote_egress {
                return Err(denied("remote egress disabled"));
            }
            if estimate < 0 || estimate > intent.max_cost_micros {
                return Err(denied("invalid quoted amount"));
            }
            if estimate > 0
                && data
                    .jobs
                    .values()
                    .any(|r| r.estimated_cost_micros > 0 && r.intent.currency != intent.currency)
            {
                return Err(denied("cannot combine currencies under one spending cap"));
            }
            if data
                .reserved()?
                .checked_add(estimate)
                .is_none_or(|n| n > data.project_budget_cap_micros)
            {
                return Err(denied("project budget cap exceeded"));
            }
            let job_id = format!("job_{}", key);
            let now = Utc::now().to_rfc3339();
            let state = if intent.egress == JobEgress::Local && estimate == 0 {
                JobState::Running
            } else {
                JobState::PendingApproval
            };
            let rec = JobRecord {
                job_id: job_id.clone(),
                state,
                idempotency_key: key.clone(),
                intent,
                estimated_cost_micros: estimate,
                actual_cost_micros: 0,
                authorization_expiry: None,
                created_at: now.clone(),
                updated_at: now,
                output_uri: None,
                error: None,
            };
            data.by_idempotency.insert(key, job_id.clone());
            data.jobs.insert(job_id, rec.clone());
            Ok((rec, false))
        })?;
        if !result.1 {
            if let Some(file) = lease {
                self.local_leases.insert(result.0.job_id.clone(), file);
            }
        }
        Ok(result)
    }
    pub fn approve(
        &mut self,
        id: &str,
        reviewed_key: &str,
        quote: i64,
        expires: i64,
    ) -> OvpResult<JobRecord> {
        self.update(|data| {
            let allowed = data.allow_remote_egress;
            let r = data.job(id)?;
            if r.state != JobState::PendingApproval
                || r.idempotency_key != reviewed_key
                || r.estimated_cost_micros != quote
                || expires <= Utc::now().timestamp()
                || (r.intent.egress == JobEgress::Remote && !allowed)
            {
                return Err(denied("stale or mismatched job approval"));
            }
            r.authorization_expiry = Some(expires);
            r.state = JobState::Queued;
            r.updated_at = Utc::now().to_rfc3339();
            Ok(r.clone())
        })
    }
    pub fn start(&mut self, id: &str) -> OvpResult<JobRecord> {
        self.update(|data| {
            let allowed = data.allow_remote_egress;
            if data.reserved()? > data.project_budget_cap_micros {
                return Err(denied("spending policy changed"));
            }
            let r = data.job(id)?;
            if r.state != JobState::Queued
                || r.authorization_expiry.unwrap_or(0) <= Utc::now().timestamp()
                || (r.intent.egress == JobEgress::Remote && !allowed)
            {
                return Err(denied("no current authorization to dispatch"));
            }
            r.state = JobState::Running;
            r.updated_at = Utc::now().to_rfc3339();
            Ok(r.clone())
        })
    }
    pub fn complete(
        &mut self,
        id: &str,
        cost: i64,
        output: Option<String>,
    ) -> OvpResult<JobRecord> {
        let result = self.update(|data| {
            let r = data.job(id)?;
            if r.state == JobState::Completed
                && r.actual_cost_micros == cost
                && r.output_uri == output
            {
                return Ok(r.clone());
            }
            if !matches!(
                r.state,
                JobState::Running | JobState::Interrupted | JobState::CancelRequested
            ) || cost < 0
                || cost > r.estimated_cost_micros
                || cost > r.intent.max_cost_micros
            {
                return Err(denied("unapproved completion or charge"));
            }
            r.state = JobState::Completed;
            r.actual_cost_micros = cost;
            r.output_uri = output;
            r.error = None;
            r.updated_at = Utc::now().to_rfc3339();
            let result = r.clone();
            data.total_spent_micros = data
                .total_spent_micros
                .checked_add(cost)
                .ok_or_else(|| denied("job budget overflow"))?;
            Ok(result)
        })?;
        self.local_leases.remove(id);
        Ok(result)
    }
    fn transition(&mut self, id: &str, next: JobState, reason: &str) -> OvpResult<JobRecord> {
        let result = self.update(|data| {
            use JobState::*;
            let r = data.job(id)?;
            if r.state == next {
                return Ok(r.clone());
            }
            if !matches!(
                (r.state, next),
                (PendingApproval | Queued, Cancelled)
                    | (Running | Interrupted, CancelRequested)
                    | (Running | Interrupted | CancelRequested, Failed)
                    | (Running, Interrupted)
                    | (CancelRequested, Cancelled)
            ) {
                return Err(denied("invalid job transition"));
            }
            r.state = next;
            r.error = Some(reason.into());
            r.updated_at = Utc::now().to_rfc3339();
            Ok(r.clone())
        })?;
        self.local_leases.remove(id);
        Ok(result)
    }
    pub fn interrupt(&mut self, id: &str, reason: &str) -> OvpResult<JobRecord> {
        self.transition(id, JobState::Interrupted, reason)
    }
    pub fn fail(&mut self, id: &str, reason: &str) -> OvpResult<JobRecord> {
        self.transition(id, JobState::Failed, reason)
    }
    pub fn request_cancel(&mut self, id: &str) -> OvpResult<JobRecord> {
        self.transition(id, JobState::CancelRequested, "cancellation requested")
    }
    pub fn cancel(&mut self, id: &str, reason: &str) -> OvpResult<JobRecord> {
        self.transition(id, JobState::Cancelled, reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_local_jobs_only_after_failure_or_lease_release() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = JobLedger::open(dir.path(), 0).unwrap();
        let mut b = JobLedger::open(dir.path(), 0).unwrap();
        let intent = JobIntent {
            provider_id: "test".into(),
            action: "plate.test".into(),
            inputs: vec![],
            settings: BTreeMap::new(),
            revision: 0,
            max_cost_micros: 0,
            currency: JobCurrency::USD,
            egress: JobEgress::Local,
        };
        let (job, _) = a.submit(intent.clone(), 0).unwrap();
        assert!(b.submit(intent.clone(), 0).unwrap().1);
        a.fail(&job.job_id, "interrupted").unwrap();
        assert!(!b.submit(intent.clone(), 0).unwrap().1);
        drop(b);
        assert!(!a.submit(intent, 0).unwrap().1);
    }

    #[test]
    fn durable_quotes_late_results_and_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = JobLedger::open(dir.path(), 100).unwrap();
        let mut b = JobLedger::open(dir.path(), 100).unwrap();
        a.set_policy(100, true).unwrap();
        let intent = JobIntent {
            provider_id: "test".into(),
            action: "plate.test".into(),
            inputs: vec![],
            settings: BTreeMap::new(),
            revision: 5,
            max_cost_micros: 90,
            currency: JobCurrency::USD,
            egress: JobEgress::Remote,
        };
        let (job, _) = a.submit(intent.clone(), 70).unwrap();
        let id = &job.job_id;
        assert!(b.submit(intent.clone(), 70).unwrap().1);
        let mut other = intent.clone();
        other.revision = 6;
        assert!(b.submit(other.clone(), 40).is_err());
        let expiry = Utc::now().timestamp() + 100;
        assert!(b.approve(id, &job.idempotency_key, 60, expiry).is_err());
        assert!(b.approve(id, &job.idempotency_key, 70, 0).is_err());
        a.approve(id, &job.idempotency_key, 70, expiry).unwrap();
        b.start(id).unwrap();
        a.interrupt(id, "transport lost").unwrap();
        let mut reopened = JobLedger::open(dir.path(), 100).unwrap();
        assert!(reopened.submit(intent, 70).unwrap().1);
        assert!(reopened.start(id).is_err());
        assert!(reopened.complete(id, 71, None).is_err());
        let done = b.complete(id, 60, Some("take.mov".into())).unwrap();
        assert!(done.ready_for_review(5));
        assert!(!done.ready_for_review(6));
        assert_eq!(done.mcp_status()["state"], "succeeded");
        assert!(a.complete(id, 60, Some("take.mov".into())).is_ok());
        assert!(b.cancel(id, "late cancellation").is_err());
        let (cancel, _) = a.submit(other, 40).unwrap();
        b.approve(&cancel.job_id, &cancel.idempotency_key, 40, expiry)
            .unwrap();
        b.start(&cancel.job_id).unwrap();
        a.request_cancel(&cancel.job_id).unwrap();
        b.cancel(&cancel.job_id, "confirmed").unwrap();
        assert!(a.complete(&cancel.job_id, 40, None).is_err());
        assert_eq!(
            JobLedger::open(dir.path(), 100)
                .unwrap()
                .total_spent_micros(),
            60
        );
    }
}
