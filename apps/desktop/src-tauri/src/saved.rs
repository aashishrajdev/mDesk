//! Small settings files in the app's data folder.

use std::{error::Error, fs, io, path::Path};

use serde::{Serialize, de::DeserializeOwned};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// A missing file is the default. An unreadable one is an error, so nobody's choice is forgotten.
pub fn load<T: DeserializeOwned + Default>(file: &Path) -> Result<T> {
    match fs::read(file) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}

/// Replaces the whole file at once, so a crash can't leave half of it.
pub fn save(file: &Path, value: &impl Serialize) -> Result<()> {
    let tmp = file.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec(value)?)?;
    Ok(fs::rename(tmp, file)?)
}
