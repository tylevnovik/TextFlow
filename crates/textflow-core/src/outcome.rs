//! The persistence boundary is observed in-process. It is never serialized
//! into projects or inferred from a localized diagnostic.
use std::fmt;

/// Attach *after* an irreversible write, at the first fallible step following
/// it. Anyhow retains typed contexts when another operation wraps the error.
#[derive(Debug)]
pub(crate) struct Committed(pub &'static str);

impl fmt::Display for Committed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// A matrix commits each successful variant separately. The *current*
/// variant may still be stopped cleanly, unlike a failed post-commit hook.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SavedVariants(pub usize);

impl fmt::Display for SavedVariants {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "已保存此前 {} 组实验结果", self.0)
    }
}

/// Final failure delivered by the project worker. A disconnected worker
/// has no final response and the caller must verify the outcome separately.
#[derive(Debug)]
pub struct Failure {
    committed: bool,
    message: String,
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self {
            committed: error.is::<Committed>() || error.is::<SavedVariants>(),
            message: format!("{error:#}"),
        }
    }
}

impl Failure {
    pub fn was_committed(&self) -> bool {
        self.committed
    }

    pub fn into_message(self) -> String {
        self.message
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_survives_wrapping_and_does_not_depend_on_copy() {
        let err = anyhow::anyhow!("disk full")
            .context(Committed("committed"))
            .context("finishing");
        let failure = Failure::from(err);
        assert!(failure.was_committed());
        assert_eq!(failure.into_message(), "finishing: committed: disk full");
        let rejected = anyhow::anyhow!("操作已提交？这是提交前的校验错误");
        assert!(!Failure::from(rejected).was_committed());
    }
}
