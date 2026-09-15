//! In-memory journal stand-in. Bytes stay in process; nothing is written to
//! disk. Terminal outcomes follow `contracts/journal-handoff.md` §3.

use crate::policy::epoch::Epochs;
use crate::policy::ids::{GrantId, RetentionClass, SourceId, WorkspaceId};
use zeroize::Zeroize;

pub struct Submission {
    pub id: u64,
    pub workspace: WorkspaceId,
    pub source: SourceId,
    pub epochs: Epochs,
    pub grants: Vec<GrantId>,
    pub retention: RetentionClass,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct Retained {
    pub id: u64,
    pub workspace: WorkspaceId,
    pub source: SourceId,
    pub epochs: Epochs,
    pub grants: Vec<GrantId>,
    pub retention: RetentionClass,
    pub bytes: Vec<u8>,
}

impl Drop for Retained {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

#[derive(Default)]
pub struct TestSink {
    next_id: u64,
    retained: Vec<Retained>,
}

impl TestSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// Runtime-owned idempotency key (`journal-handoff.md` §1). Allocated
    /// before [`Self::submit`] so a retry can reuse it.
    pub fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Accept and commit in one step. B2 replaces this with an accept that can
    /// stall, fail, or wait for `quiesced`. The caller supplies `submission.id`.
    pub fn submit(&mut self, mut submission: Submission) -> u64 {
        let id = submission.id;
        let bytes = std::mem::take(&mut submission.bytes);
        self.retained.push(Retained {
            id,
            workspace: submission.workspace,
            source: submission.source,
            epochs: submission.epochs,
            grants: submission.grants,
            retention: submission.retention,
            bytes,
        });
        id
    }

    pub fn count(&self) -> usize {
        self.retained.len()
    }

    pub fn retained(&self) -> &[Retained] {
        &self.retained
    }

    pub fn is_empty(&self) -> bool {
        self.retained.is_empty()
    }
}
