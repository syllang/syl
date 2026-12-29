//! A single immutable snapshot per resolved path. Digest the raw bytes before
//! decoding them. Reusing an image across declarations still checks every pin.
use crate::{FsVfs, Vfs, manifest::sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone)]
pub(super) struct Image {
    pub(super) canonical: PathBuf,
    pub(super) digest: String,
    pub(super) text: Arc<str>,
}

impl Image {
    pub(super) fn load(path: &Path, pin: Option<&str>) -> Result<Self, String> {
        let canonical = FsVfs.canonicalize(path).map_err(|err| err.to_string())?;
        if FsVfs
            .children(&canonical)
            .map_err(|err| err.to_string())?
            .is_some()
        {
            return Err("expected a regular memory image file".into());
        }
        let bytes = FsVfs
            .read_bytes(&canonical)
            .map_err(|err| err.to_string())?;
        let digest = sha256(&bytes);
        verify(pin, &digest)?;
        let text = String::from_utf8(bytes)
            .map_err(|err| err.to_string())?
            .into();
        Ok(Self {
            canonical,
            digest,
            text,
        })
    }
}

pub(super) fn verify(pin: Option<&str>, digest: &str) -> Result<(), String> {
    if let Some(expected) = pin
        && expected != digest
    {
        return Err(format!(
            "SHA-256 mismatch, expected {expected}, found {digest}"
        ));
    }
    Ok(())
}
