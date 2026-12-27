use super::WorkspaceState;
use crate::SylLanguageServer;
use std::{path::Path, sync::Arc};
use syl_session::LOCK_FILE_NAME;
use tower_lsp::lsp_types::{
    DidChangeWatchedFilesRegistrationOptions, FileSystemWatcher, GlobPattern, MessageType, OneOf,
    Registration, RelativePattern, Unregistration, Url, WatchKind,
};

const REGISTRATION_ID: &str = "syl-workspace-watchers";
const METHOD: &str = "workspace/didChangeWatchedFiles";

// Watch literal paths even when a workspace or a package name contains glob
// metacharacters. LSP patterns use forward slashes on every platform.
fn literal(path: &Path) -> String {
    let mut pattern = String::new();
    for c in path.to_string_lossy().chars() {
        if c == std::path::MAIN_SEPARATOR {
            pattern.push('/');
        } else if matches!(c, '[' | ']' | '{' | '}' | '*' | '?') {
            pattern.push('[');
            pattern.push(c);
            pattern.push(']');
        } else {
            pattern.push(c);
        }
    }
    pattern
}

impl WorkspaceState {
    // A string glob is interpreted inside the client's workspace folders.
    // A relative glob with a concrete base URI can also watch dependencies
    // and parent manifests outside those folders.
    fn scoped_pattern(&self, base: &Path, pattern: &str) -> GlobPattern {
        if self.relative_watch_patterns
            && let Ok(uri) = Url::from_file_path(base)
        {
            return GlobPattern::Relative(RelativePattern {
                base_uri: OneOf::Right(uri),
                pattern: pattern.to_owned(),
            });
        }
        GlobPattern::String(format!("{}/{pattern}", literal(base).trim_end_matches('/')))
    }

    fn file_pattern(&self, file: &Path) -> GlobPattern {
        match (file.parent(), file.file_name()) {
            (Some(base), Some(name)) => self.scoped_pattern(base, &literal(Path::new(name))),
            _ => GlobPattern::String(literal(file)),
        }
    }

    pub(super) fn registration(&self) -> Registration {
        let patterns = ["**/*.syl", "**/syl.toml", "**/syl.lock"]
            .map(|pattern| GlobPattern::String(pattern.to_owned()))
            .into_iter()
            .chain(
                self.manifest_path
                    .iter()
                    .chain(&self.watched_opaque_paths)
                    .chain(&self.ip_files)
                    .map(|path| self.file_pattern(path)),
            )
            .chain(
                self.manifest_path
                    .iter()
                    .map(|path| self.file_pattern(&path.with_file_name(LOCK_FILE_NAME))),
            )
            .chain(self.dependency_roots.iter().flat_map(|root| {
                ["syl.toml", "**/*.syl"].map(|pattern| self.scoped_pattern(root, pattern))
            }));
        let watchers = patterns
            .map(|glob_pattern| FileSystemWatcher {
                glob_pattern,
                kind: Some(WatchKind::all()),
            })
            .collect();
        Registration {
            id: REGISTRATION_ID.into(),
            method: METHOD.into(),
            register_options: Some(
                serde_json::to_value(DidChangeWatchedFilesRegistrationOptions { watchers })
                    .expect("watcher options are serializable"),
            ),
        }
    }
}

impl SylLanguageServer {
    pub(crate) async fn register_file_watchers(&self) {
        let registration_lock = Arc::clone(&self.workspace.lock().await.watcher_registration);
        let _registration = registration_lock.lock().await;
        let (registration, was_registered) = {
            let workspace = self.workspace.lock().await;
            if !workspace.dynamic_watcher_registration {
                return;
            }
            (workspace.registration(), workspace.watcher_registered)
        };
        if was_registered {
            if let Err(error) = self
                .client
                .unregister_capability(vec![Unregistration {
                    id: REGISTRATION_ID.into(),
                    method: METHOD.into(),
                }])
                .await
            {
                self.client
                    .log_message(
                        MessageType::WARNING,
                        format!("Syl watcher unregistration failed: {error}"),
                    )
                    .await;
                return;
            }
            self.workspace.lock().await.watcher_registered = false;
        }
        match self.client.register_capability(vec![registration]).await {
            Ok(()) => self.workspace.lock().await.watcher_registered = true,
            Err(error) => self.client.log_message(MessageType::WARNING, format!("Syl watcher registration failed; static file notifications remain supported: {error}")).await,
        }
    }
}
