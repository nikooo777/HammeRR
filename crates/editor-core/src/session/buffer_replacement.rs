use super::*;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BufferReplacementReview {
    scope: String,
    generation: u64,
    revision: u64,
    save_serial: u64,
    partition: Option<u64>,
    content: u64,
    requires_discard: bool,
    drafts: BTreeMap<&'static str, serde_json::Value>,
}

impl BufferReplacementReview {
    pub fn requires_discard(&self) -> bool {
        self.requires_discard
    }

    pub fn token(&self) -> String {
        let drafts = serde_json::to_vec(&self.drafts).expect("Draft identity is serializable");
        let digest = Sha256::digest(&drafts);
        format!(
            "buffer-v2:{}:{}:{}:{}:{}:{}:{:x}",
            self.scope,
            self.generation,
            self.revision,
            self.save_serial,
            self.partition
                .map_or_else(|| "none".into(), |token| token.to_string()),
            self.content,
            digest,
        )
    }
}

impl Session {
    pub fn buffer_replacement_review(&self) -> BufferReplacementReview {
        let close = self.document_close_review();
        BufferReplacementReview {
            scope: self.buffer_review_scope.clone(),
            generation: self.document_generation,
            revision: self.document.revision(),
            save_serial: self.history_save_serial,
            partition: self.partition_preview_token(),
            content: self.content_profile_intent(),
            requires_discard: close.requires_discard(),
            drafts: close.into_replacement_drafts(),
        }
    }

    pub fn buffer_replacement_review_from_token(
        &self,
        token: &str,
    ) -> Result<BufferReplacementReview, String> {
        let review = self.buffer_replacement_review();
        if token != review.token() {
            return Err(Self::stale_replacement_review());
        }
        Ok(review)
    }

    pub fn ensure_buffer_replacement_review(
        &self,
        review: &BufferReplacementReview,
    ) -> Result<(), String> {
        if review != &self.buffer_replacement_review() {
            return Err(Self::stale_replacement_review());
        }
        Ok(())
    }

    fn stale_replacement_review() -> String {
        "Map changed since replacement was reviewed; review the current map and try again".into()
    }

    pub fn open_reviewed(
        &mut self,
        actor: Actor,
        path: &Path,
        discard_changes: bool,
        review: &BufferReplacementReview,
    ) -> Result<String, String> {
        self.open_inner(actor, path, discard_changes, true, Some(review))
    }

    pub fn new_map_reviewed(
        &mut self,
        actor: Actor,
        discard_changes: bool,
        review: &BufferReplacementReview,
    ) -> Result<(), String> {
        self.new_map_inner(actor, discard_changes, Some(review))
    }

    pub fn open_recent_map_reviewed(
        &mut self,
        actor: Actor,
        path: &Path,
        discard_changes: bool,
        review: &BufferReplacementReview,
    ) -> Result<String, String> {
        let request = self.begin_open_recent_map(path, discard_changes, review, None)?;
        let report = self.finish_recent_map(actor, request.run())?;
        Ok(report["message"]
            .as_str()
            .unwrap_or("Opened recent map")
            .into())
    }

    pub fn restore_recovery_snapshot_reviewed(
        &mut self,
        actor: Actor,
        id: &str,
        discard_changes: bool,
        expected: Option<(u64, u64)>,
        review: &BufferReplacementReview,
    ) -> Result<(), String> {
        self.restore_recovery_snapshot_inner(actor, id, discard_changes, expected, Some(review))
    }

    pub fn ensure_document_generation(&self, expected: Option<u64>) -> Result<(), String> {
        if expected.is_some_and(|expected| expected != self.document_generation) {
            return Err("The map was replaced while choosing a file; try again".into());
        }
        Ok(())
    }

    pub fn save_for_generation(
        &mut self,
        actor: Actor,
        path: Option<&Path>,
        expected_generation: Option<u64>,
    ) -> Result<PathBuf, String> {
        self.ensure_document_generation(expected_generation)?;
        self.save(actor, path)
    }

    pub fn begin_compile_for_generation(
        &mut self,
        actor: Actor,
        path: Option<&Path>,
        expected_generation: Option<u64>,
    ) -> Result<compilation::CompileRequest, String> {
        self.ensure_document_generation(expected_generation)?;
        self.begin_compile(actor, path)
    }
}
