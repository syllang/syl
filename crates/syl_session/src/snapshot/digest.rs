//! Identity for short-lived queries against equivalent, independently loaded
//! snapshots. Never persist this value as a build artifact or package lock.
use super::AnalysisSnapshot;
use crate::{CancellationToken, ProjectError};
use sha2::{Digest, Sha256};
use std::hash::{Hash, Hasher};
use syl_syntax::Item;

impl AnalysisSnapshot {
    /// Lowercase SHA-256 of the loaded analysis inputs. Logical URIs, module
    /// paths, resolved imports, exact UTF-8 contents and external opaque
    /// contracts participate. Editor versions and disk/overlay origins do not.
    ///
    /// Use this within the same toolchain to check a proposed edit or page
    /// against another snapshot. Versioned requests must also check their
    /// document versions. This does not cover unreferenced files or binary IP.
    pub fn content_digest(&self, token: &CancellationToken) -> Result<String, ProjectError> {
        Self::check_cancellation(token)?;
        if let Some(digest) = self.content_digest.get() {
            return Ok(digest.clone());
        }
        let mut files = self
            .files()
            .iter()
            .map(|file| {
                let source = self
                    .source_map()
                    .file(file.source_id())
                    .expect("every analysis file belongs to the snapshot source map");
                (source.artifact_uri(), file, source.text())
            })
            .collect::<Vec<_>>();
        // Bundled standard-library modules use stable artifact URIs even if
        // the CLI and editor extracted them to different temporary roots.
        files.sort_unstable_by_key(|&(uri, file, _)| (uri, file.module_path()));
        let mut hash = ContentHash(Sha256::new());
        hash.write(b"syl.analysis.inputs.v1");
        hash.write_usize(files.len());
        for (uri, file, text) in files {
            Self::check_cancellation(token)?;
            hash.write(uri.as_bytes());
            file.module_path().hash(&mut hash);
            hash.write_usize(text.len());
            for chunk in text.as_bytes().chunks(64 * 1024) {
                Self::check_cancellation(token)?;
                hash.0.update(chunk);
            }
            // An alias can be rebound without changing the importing text
            // or the set of loaded modules.
            for item in &file.ast().items {
                if let Item::Use(item) = item {
                    file.scope.canonical(&item.path).ok().hash(&mut hash);
                }
            }
        }
        hash.write_usize(self.frozen_opaque.len());
        for summary in self.frozen_opaque.summaries() {
            Self::check_cancellation(token)?;
            summary.hash(&mut hash);
        }
        Self::check_cancellation(token)?;
        Ok(self
            .content_digest
            .get_or_init(|| format!("{:x}", hash.0.finalize()))
            .clone())
    }
}

// Feed the complete, length-framed representation into SHA-256. In particular
// a newly added opaque summary field participates via its derived Hash impl.
struct ContentHash(Sha256);

impl Hasher for ContentHash {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
    }

    fn write_usize(&mut self, n: usize) {
        self.write(&(n as u64).to_le_bytes());
    }

    fn write_isize(&mut self, n: isize) {
        self.write(&(n as i64).to_le_bytes());
    }

    fn write_u64(&mut self, n: u64) {
        self.write(&n.to_le_bytes());
    }

    fn finish(&self) -> u64 {
        let digest = self.0.clone().finalize();
        u64::from_le_bytes(digest[..8].try_into().expect("SHA-256 has 32 bytes"))
    }
}

#[cfg(test)]
#[path = "digest_tests.rs"]
mod tests;
