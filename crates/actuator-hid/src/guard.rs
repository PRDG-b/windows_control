/// One CLI process owns the HID input stream. Never auto-removes a stale lock:
/// a crashed owner's uncertain input must be investigated before resuming.
pub struct InputGuard {
    path: std::path::PathBuf,
    file: Option<std::fs::File>,
}

impl InputGuard {
    pub fn acquire(path: &std::path::Path) -> Result<Self, String> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|_| {
                "HID input lock unavailable; another command or stale lock exists".to_string()
            })?;
        Ok(Self {
            path: path.into(),
            file: Some(file),
        })
    }
}

impl Drop for InputGuard {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = std::fs::remove_file(&self.path);
    }
}
