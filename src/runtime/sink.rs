//! In-memory journal stand-in. Bytes stay in process; nothing is written to
//! disk. Terminal outcomes follow `contracts/journal-handoff.md` §3.

use crate::policy::epoch::Epochs;
use crate::policy::ids::{GrantId, RetentionClass, SourceId, SubmissionId, WorkspaceId};
use zeroize::Zeroize;

pub struct Submission {
    pub id: SubmissionId,
    pub workspace: WorkspaceId,
    pub source: SourceId,
    pub epochs: Epochs,
    pub grants: Vec<GrantId>,
    pub retention: RetentionClass,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct Retained {
    pub id: SubmissionId,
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
    retained: Vec<Retained>,
}

impl TestSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// Accept and commit in one step. B2 replaces this with an accept that can
    /// stall, fail, or wait for `quiesced`. The caller supplies `submission.id`.
    pub fn submit(&mut self, mut submission: Submission) -> SubmissionId {
        let id = submission.id;
        let bytes = std::mem::take(&mut submission.bytes);
        self.retained.push(Retained {
            id: id.clone(),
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
