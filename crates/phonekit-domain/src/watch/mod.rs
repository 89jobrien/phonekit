//! Watch state machine: snapshot diffing, quiet period, sync decisions.

use crate::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
pub type Snapshot = HashMap<PathBuf, (u64, SystemTime)>;

/// Tracks directory snapshots and decides when a stable set of changes is
/// ready to sync. Polling (not inotify) because Android shared storage is
/// served over FUSE, where inotify events are unreliable.
#[derive(Debug)]
pub struct WatchState {
    synced: Snapshot,
    last: Snapshot,
    pending_since: Option<SystemTime>,
    quiet: Duration,
}

impl WatchState {
    pub fn new(quiet: Duration) -> Self {
        WatchState {
            synced: Snapshot::new(),
            last: Snapshot::new(),
            pending_since: None,
            quiet,
        }
    }

    /// Seeds the baseline so pre-existing files are not re-synced on start.
    pub fn prime(&mut self, snap: Snapshot) {
        self.synced = snap.clone();
        self.last = snap;
        self.pending_since = None;
    }

    /// Feeds one poll. Returns files to sync once the snapshot has been
    /// stable (unchanged) for at least the quiet period.
    pub fn observe(&mut self, snap: Snapshot, now: SystemTime) -> Vec<PathBuf> {
        if snap != self.last {
            self.last = snap;
            self.pending_since = Some(now);
            return Vec::new();
        }
        let Some(since) = self.pending_since else {
            return Vec::new();
        };
        if now.duration_since(since).unwrap_or_default() < self.quiet {
            return Vec::new();
        }
        let mut changed = Vec::new();
        for (path, meta) in &self.last {
            if self.synced.get(path) != Some(meta) {
                changed.push(path.clone());
            }
        }
        self.synced = self.last.clone();
        self.pending_since = None;
        changed.sort();
        changed
    }
}

/// One watcher poll: feed the snapshot to the state machine, sync if due.
pub fn run_once<S: PhotoSync>(
    state: &mut WatchState,
    sync: &S,
    root: &Path,
    snap: Snapshot,
    now: SystemTime,
) -> Result<Vec<PathBuf>, PhonekitError> {
    let changed = state.observe(snap, now);
    if !changed.is_empty() {
        sync.sync(root, &changed)?;
    }
    Ok(changed)
}

/// Files modified after `cutoff`, sorted (hook-sync incremental filter).
pub fn newer_than(snap: &Snapshot, cutoff: SystemTime) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = snap
        .iter()
        .filter(|(_, (_, modified))| *modified > cutoff)
        .map(|(p, _)| p.clone())
        .collect();
    files.sort();
    files
}
