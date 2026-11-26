use std::time::{Duration, Instant};

use dioxus::core::Task;

use crate::aws::download::{DownloadProgress, DownloadRequest};
use crate::aws::s3::SearchResult;
use crate::constants::{MIN_ELAPSED_FOR_ESTIMATE, MIN_ESTIMATE_STEP, MIN_FRACTION_FOR_ESTIMATE};
use crate::database::progress_curve::time_fraction_at;
use crate::database::restore::RestorePhase;
use crate::database::target::RestoreMode;
use crate::error::AppError;

#[derive(Clone, Debug, PartialEq)]
pub enum SearchState {
    Idle,
    Searching { bucket: String, prefix: String },
    Found(SearchResult),
    Failed(AppError),
}

impl SearchState {
    pub fn is_searching(&self) -> bool {
        matches!(self, Self::Searching { .. })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DownloadStatus {
    Running {
        progress: DownloadProgress,
        started_at: Instant,
    },
    Completed,
    Cancelled,
    Failed(AppError),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DownloadJob {
    pub request: DownloadRequest,
    pub file_name: String,
    /// Handle of the background task while it runs; used by Cancel.
    pub task: Option<Task>,
    pub status: DownloadStatus,
}

impl DownloadJob {
    pub fn is_running(&self) -> bool {
        matches!(self.status, DownloadStatus::Running { .. })
    }
}

/// What is being restored where, for status messages.
#[derive(Clone, Debug, PartialEq)]
pub struct RestoreJob {
    pub dump_name: String,
    pub target_name: String,
    pub database: String,
    /// "Refresh latest" downloads first; a manual sync starts at the restore script.
    pub is_download_included: bool,
    /// How existing data is cleared before restoring.
    pub restore_mode: RestoreMode,
}

impl RestoreJob {
    /// Download, Drop schemas and Recreate database depend on the job; the rest always run.
    pub fn includes_phase(&self, phase: RestorePhase) -> bool {
        match phase {
            RestorePhase::Downloading => self.is_download_included,
            RestorePhase::DroppingSchemas => self.restore_mode == RestoreMode::DropSchemas,
            RestorePhase::RecreatingDatabase => self.restore_mode == RestoreMode::RecreateDatabase,
            RestorePhase::CheckingDump | RestorePhase::Connecting | RestorePhase::RestoringData => {
                true
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RestoreResult {
    Succeeded,
    /// pg_restore finished but skipped items it could not restore (it still exits with 1).
    CompletedWithErrors {
        ignored_error_count: u32,
    },
    Failed(String),
    Cancelled,
}

/// How far `pg_restore` has got, counted in dump entries (tables, indexes, constraints…)
/// and translated into time with a learned curve, because entries differ a lot in cost.
#[derive(Clone, Debug, PartialEq)]
pub struct RestoreProgress {
    pub total_items: u32,
    pub finished_items: u32,
    /// When the data restore began; the estimate ignores earlier phases.
    pub started_at: Instant,
    /// Shape of a restore of this database: see `database::progress_curve`.
    pub curve: Vec<f32>,
    /// Predicted length of the data restore, refreshed whenever an entry finishes. Kept
    /// between updates so the time left counts down while the bar waits on a big entry.
    pub estimated_total: Option<Duration>,
    /// How far along the bar was when `estimated_total` was last set.
    estimated_at_fraction: f64,
}

impl RestoreProgress {
    pub fn new(total_items: u32, curve: Vec<f32>) -> Self {
        Self {
            total_items,
            finished_items: 0,
            started_at: Instant::now(),
            curve,
            estimated_total: None,
            estimated_at_fraction: 0.0,
        }
    }

    fn fraction_of_items_done(&self) -> f64 {
        if self.total_items == 0 {
            return 0.0;
        }
        (f64::from(self.finished_items) / f64::from(self.total_items)).min(1.0)
    }

    /// 0.0 ..= 1.0: how much of the restore *time* has passed, going by the curve.
    pub fn fraction_done(&self) -> f64 {
        time_fraction_at(&self.curve, self.fraction_of_items_done())
    }

    /// Never 100 while running, so "done" is only shown by the finished state.
    pub fn percent_done(&self) -> u32 {
        ((self.fraction_done() * 100.0).floor() as u32).min(99)
    }

    /// Call after `finished_items` changes: re-predicts the total from the pace so far.
    pub fn update_estimate(&mut self) {
        let done = self.fraction_done();
        if done < MIN_FRACTION_FOR_ESTIMATE {
            return;
        }
        // While the bar waits on a big entry, small ones keep finishing; re-predicting on
        // each would stretch the total (time spent / unchanged progress) and make the
        // time left grow. Only a real step forward earns a new prediction.
        let has_advanced = done - self.estimated_at_fraction >= MIN_ESTIMATE_STEP;
        if self.estimated_total.is_some() && !has_advanced {
            return;
        }
        self.estimated_at_fraction = done;
        self.estimated_total = Some(self.started_at.elapsed().div_f64(done));
    }

    /// `None` while too little of the restore has passed to extrapolate from.
    /// Zero once the prediction is overrun and the restore is still going.
    pub fn time_remaining(&self) -> Option<Duration> {
        let elapsed = self.started_at.elapsed();
        if elapsed < MIN_ELAPSED_FOR_ESTIMATE {
            return None;
        }
        self.estimated_total
            .map(|total| total.saturating_sub(elapsed))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RestoreState {
    Idle,
    Running {
        job: RestoreJob,
        started_at: Instant,
        phase: RestorePhase,
        /// Live progress while `phase` is `Downloading`.
        download_progress: Option<DownloadProgress>,
        /// Live progress while `phase` is `RestoringData`, once the script has counted the entries.
        restore_progress: Option<RestoreProgress>,
        /// Known once the restore script has started; Cancel stops it with a signal.
        process_group_id: Option<u32>,
        /// The background task; Cancel drops it while no process is running yet (download).
        task: Option<Task>,
    },
    Finished {
        job: RestoreJob,
        result: RestoreResult,
        elapsed: Duration,
        /// The last phase reached, so the step indicator can show where it stopped.
        reached_phase: RestorePhase,
    },
}

impl RestoreState {
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress_at(finished_items: u32) -> RestoreProgress {
        RestoreProgress {
            finished_items,
            started_at: Instant::now() - Duration::from_secs(60),
            ..RestoreProgress::new(100, vec![0.5, 1.0])
        }
    }

    #[test]
    fn time_left_waits_for_the_bar_to_move() {
        let mut progress = progress_at(50);
        assert_eq!(progress.time_remaining(), None);
        progress.update_estimate();
        // Half the time is done after 60 s, so about 60 s remain.
        let first = progress.time_remaining().unwrap();
        assert!(first.as_secs() >= 55 && first.as_secs() <= 60);
        // Same bar position, a minute later: the estimate must not stretch.
        progress.started_at -= Duration::from_secs(60);
        progress.update_estimate();
        assert!(progress.time_remaining().unwrap() < Duration::from_secs(1));
    }

    #[test]
    fn time_left_is_hidden_in_the_first_seconds() {
        let mut progress = RestoreProgress::new(100, vec![0.5, 1.0]);
        progress.finished_items = 50;
        progress.update_estimate();
        assert_eq!(progress.time_remaining(), None);
    }

    #[test]
    fn time_left_is_refreshed_when_the_bar_advances() {
        let mut progress = progress_at(50);
        progress.update_estimate();
        progress.finished_items = 75;
        progress.update_estimate();
        let remaining = progress.time_remaining().unwrap();
        assert!(remaining.as_secs() < 30);
    }

    fn job(is_download_included: bool, restore_mode: RestoreMode) -> RestoreJob {
        RestoreJob {
            dump_name: "prod.dump".to_string(),
            target_name: "Production".to_string(),
            database: "prod_db".to_string(),
            is_download_included,
            restore_mode,
        }
    }

    #[test]
    fn optional_phases_follow_the_job() {
        let shown = |job: &RestoreJob| {
            RestorePhase::ALL
                .into_iter()
                .filter(|phase| job.includes_phase(*phase))
                .count()
        };
        assert_eq!(shown(&job(false, RestoreMode::ReplaceObjects)), 3);
        assert_eq!(shown(&job(true, RestoreMode::ReplaceObjects)), 4);
        assert_eq!(shown(&job(true, RestoreMode::DropSchemas)), 5);
        assert_eq!(shown(&job(false, RestoreMode::RecreateDatabase)), 4);
        let dropping = job(false, RestoreMode::DropSchemas);
        assert!(dropping.includes_phase(RestorePhase::DroppingSchemas));
        assert!(!dropping.includes_phase(RestorePhase::RecreatingDatabase));
    }
}
