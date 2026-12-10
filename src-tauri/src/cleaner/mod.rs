//! Confirmed cleaner that moves files to the Recycle Bin or, for regenerable
//! categories with the setting on, deletes them permanently.
//!
//! Planning validates every root, execution streams files into bounded shell
//! batches, and a failed Recycle Bin move is never retried with a permanent
//! delete. The `recycle_bin` category is the one explicitly permanent action
//! from the bin itself and marks its result as such.

pub mod log;
pub mod plan;
pub mod recycle;
pub mod validate;

/// Test-only filesystem fixtures that clean up after themselves.
#[cfg(test)]
pub(crate) mod test_support {
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    /// A uniquely named directory under the process temp directory. Dropping
    /// it removes the directory and everything still inside it.
    pub(crate) struct TempFixture {
        path: PathBuf,
    }

    impl TempFixture {
        pub(crate) fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "void-cleaner-{}-{}-{tag}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("clock")
                    .as_nanos()
            ));
            std::fs::create_dir_all(&path).expect("create fixture directory");
            Self { path }
        }

        pub(crate) fn path(&self) -> &Path {
            &self.path
        }

        pub(crate) fn join(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
    }

    impl Drop for TempFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}
