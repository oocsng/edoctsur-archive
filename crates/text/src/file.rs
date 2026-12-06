use crate::buffer::{Buffer, LoadError, MAX_OPEN_BYTES};
use std::io::Write;
use std::path::Path;

/// Files over `MAX_OPEN_BYTES` are refused before they are read.
pub fn load(path: &Path) -> Result<Buffer, LoadError> {
    let bytes = std::fs::metadata(path).map_err(LoadError::Io)?.len();
    if bytes > MAX_OPEN_BYTES {
        return Err(LoadError::TooLarge { bytes });
    }
    Buffer::from_bytes(&std::fs::read(path).map_err(LoadError::Io)?)
}

/// Writes `<name>.edoctsur-tmp` next to `path`, then renames it over `path`. On any error the temp
/// file is removed and the target is untouched.
pub fn save_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp_name = path.file_name().ok_or_else(|| std::io::Error::other("path has no file name"))?.to_os_string();
    tmp_name.push(".edoctsur-tmp");
    let tmp = path.with_file_name(tmp_name);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}
