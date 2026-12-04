//! 系统候选与独立词语释义进程之间的一次性请求。
use serde::{Deserialize, Serialize};

pub const CANDIDATE_DEFINITION_VERSION: u32 = 1;
pub const MAX_CANDIDATE_HEADWORD_BYTES: usize = 512;
pub const MAX_CANDIDATE_DEFINITION_BYTES: usize = 16 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateDefinitionRequest {
    pub version: u32,
    pub id: u64,
    pub headword: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateDefinitionReply {
    pub version: u32,
    pub id: u64,
    pub outcome: CandidateDefinitionOutcome,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum CandidateDefinitionOutcome {
    Ready { contents: String },
    Empty,
    Disabled,
    Unavailable,
    InvalidResource,
}

impl CandidateDefinitionReply {
    pub fn matches_request(&self, id: u64) -> bool {
        self.version == CANDIDATE_DEFINITION_VERSION
            && id != 0
            && self.id == id
            && match &self.outcome {
                CandidateDefinitionOutcome::Ready { contents } => {
                    crate::validate_text(contents, MAX_CANDIDATE_DEFINITION_BYTES).is_ok()
                }
                _ => true,
            }
    }
}
