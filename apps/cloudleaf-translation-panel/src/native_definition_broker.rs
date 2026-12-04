//! 一次性后台释义进程，输入只来自父进程继承的私有管道。
use crate::definitions::{DefinitionDirection, lookup_native_definition};
use cloudleaf_translation::TranslationError;
use cloudleaf_translation_ipc::{
    CANDIDATE_DEFINITION_VERSION, CandidateDefinitionOutcome, CandidateDefinitionReply,
    CandidateDefinitionRequest, IpcError, MAX_CANDIDATE_DEFINITION_BYTES,
    MAX_CANDIDATE_HEADWORD_BYTES, read_frame, write_frame,
};
use std::io::{Read, Write};
use std::path::Path;

pub fn run(directory: &Path, input: impl Read, output: impl Write) -> Result<(), IpcError> {
    run_query(
        directory,
        DefinitionDirection::ChineseHeadword,
        input,
        output,
    )
}

pub fn run_english(directory: &Path, input: impl Read, output: impl Write) -> Result<(), IpcError> {
    run_query(directory, DefinitionDirection::EnglishGloss, input, output)
}

fn run_query(
    directory: &Path,
    direction: DefinitionDirection,
    input: impl Read,
    output: impl Write,
) -> Result<(), IpcError> {
    let request =
        read_frame::<CandidateDefinitionRequest>(input)?.ok_or(IpcError::InvalidMessage)?;
    if request.version != CANDIDATE_DEFINITION_VERSION {
        return Err(IpcError::InvalidProtocolVersion);
    }
    if request.id == 0
        || request.headword.trim().is_empty()
        || request.headword.len() > MAX_CANDIDATE_HEADWORD_BYTES
        || request.headword.contains('\0')
        || !directory.is_absolute()
    {
        return Err(IpcError::InvalidInput);
    }
    let outcome = match lookup_native_definition(directory, &request.headword, direction) {
        Ok(Some(value)) if value.total > 0 => {
            let mut contents = value.text;
            const LIMIT_NOTE: &str = "\n其余释义可在设置中心查看。";
            if contents.len() > MAX_CANDIDATE_DEFINITION_BYTES {
                let mut limit = MAX_CANDIDATE_DEFINITION_BYTES - LIMIT_NOTE.len();
                while !contents.is_char_boundary(limit) {
                    limit -= 1;
                }
                contents.truncate(limit);
                contents.push_str(LIMIT_NOTE);
            }
            CandidateDefinitionOutcome::Ready { contents }
        }
        Ok(Some(_)) => CandidateDefinitionOutcome::Empty,
        Ok(None) => CandidateDefinitionOutcome::Disabled,
        Err(TranslationError::ProviderUnavailable) => CandidateDefinitionOutcome::Unavailable,
        Err(_) => CandidateDefinitionOutcome::InvalidResource,
    };
    write_frame(
        output,
        &CandidateDefinitionReply {
            version: CANDIDATE_DEFINITION_VERSION,
            id: request.id,
            outcome,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_definition_round_trips_only_the_request_identity() {
        let directory = std::env::temp_dir().join(format!(
            "cloudleaf-definition-disabled-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        assert!(!directory.exists());
        let reply = |id, version, word: &str| {
            let mut request = Vec::new();
            write_frame(
                &mut request,
                &CandidateDefinitionRequest {
                    id,
                    version,
                    headword: word.into(),
                },
            )
            .unwrap();
            let mut output = Vec::new();
            run(&directory, request.as_slice(), &mut output)?;
            read_frame::<CandidateDefinitionReply>(output.as_slice())?
                .ok_or(IpcError::InvalidResponse)
        };
        let enabled = reply(8, CANDIDATE_DEFINITION_VERSION, "你").unwrap();
        assert!(enabled.matches_request(8));
        assert!(!enabled.matches_request(9));
        assert!(matches!(
            enabled.outcome,
            CandidateDefinitionOutcome::Disabled
        ));
        assert_eq!(
            reply(8, 0, "你").err(),
            Some(IpcError::InvalidProtocolVersion)
        );
        assert_eq!(
            reply(0, CANDIDATE_DEFINITION_VERSION, "你").err(),
            Some(IpcError::InvalidInput)
        );
        assert_eq!(
            reply(8, CANDIDATE_DEFINITION_VERSION, "").err(),
            Some(IpcError::InvalidInput)
        );
    }
}
