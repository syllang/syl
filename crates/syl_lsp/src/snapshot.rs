//! One immutable analysis and its most recently used hardware specialization.
//! A cursor can resolve to many instances. Choosing one should not specialize
//! the same design again. Each request still computes its own bounded paths.
use std::sync::{Arc, Mutex};
use syl_session::{
    AnalysisSnapshot, CancellationToken, DocumentUri,
    hardware::{Bindings, HardwareError, HardwareIndex},
};

#[derive(Debug)]
struct Entry {
    uri: DocumentUri,
    top: Option<String>,
    parameters: Bindings,
    index: Arc<HardwareIndex>,
}

#[derive(Debug)]
pub(crate) struct EditorSnapshot {
    pub(crate) analysis: Arc<AnalysisSnapshot>,
    active: Mutex<Option<Entry>>,
}

impl EditorSnapshot {
    pub(crate) fn new(analysis: Arc<AnalysisSnapshot>) -> Self {
        Self {
            analysis,
            active: Mutex::default(),
        }
    }

    pub(crate) fn index_for(
        &self,
        uri: &DocumentUri,
        top: Option<&str>,
        parameters: &Bindings,
        token: &CancellationToken,
    ) -> Result<Arc<HardwareIndex>, HardwareError> {
        if token.is_cancelled() {
            return Err(HardwareError::Cancelled);
        }
        if let Some(entry) = self
            .active
            .lock()
            .expect("hardware cache is usable")
            .as_ref()
            && &entry.uri == uri
            && entry.top.as_deref() == top
            && &entry.parameters == parameters
        {
            return Ok(Arc::clone(&entry.index));
        }
        // Neither specialization nor dropping the previous graph holds the lock.
        let index = Arc::new(HardwareIndex::with_parameters(
            &self.analysis,
            Some(uri),
            top,
            parameters,
            token,
        )?);
        let entry = Entry {
            uri: uri.clone(),
            top: top.map(str::to_owned),
            parameters: parameters.clone(),
            index: Arc::clone(&index),
        };
        let mut slot = self.active.lock().expect("hardware cache is usable");
        if token.is_cancelled() {
            return Err(HardwareError::Cancelled);
        }
        let previous = slot.replace(entry);
        drop(slot);
        drop(previous);
        Ok(index)
    }
}
