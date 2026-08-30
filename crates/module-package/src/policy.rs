use std::collections::BTreeSet;

/// Default maximum size accepted for one unpacked external module source tree.
pub const DEFAULT_MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;

/// Host-side policy applied before an external module is trusted as a build input.
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent security switches map directly to user-visible policy"
)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourcePolicy {
    pub allow_network: bool,
    pub allow_local_git: bool,
    pub allow_build_scripts: bool,
    pub allow_generated_code: bool,
    pub allow_unsafe_code: bool,
    pub allow_proc_macros: bool,
    pub allow_native_dependencies: bool,
    pub allow_unlocked_builds: bool,
    pub allow_dirty_paths: bool,
    pub allowed_licenses: BTreeSet<String>,
    pub denied_licenses: BTreeSet<String>,
    pub max_source_bytes: u64,
    pub max_source_files: usize,
}

impl Default for SourcePolicy {
    fn default() -> Self {
        Self {
            allow_network: true,
            allow_local_git: false,
            allow_build_scripts: false,
            allow_generated_code: false,
            allow_unsafe_code: false,
            allow_proc_macros: false,
            allow_native_dependencies: false,
            allow_unlocked_builds: false,
            allow_dirty_paths: false,
            allowed_licenses: BTreeSet::new(),
            denied_licenses: BTreeSet::new(),
            max_source_bytes: DEFAULT_MAX_SOURCE_BYTES,
            max_source_files: 4_096,
        }
    }
}

impl SourcePolicy {
    /// Validates policy limits before they are used for filesystem traversal.
    ///
    /// # Errors
    ///
    /// Returns an error when a configured limit is zero or unreasonably large.
    pub fn validate(&self) -> Result<(), String> {
        if self.max_source_bytes == 0 || self.max_source_bytes > 1024 * 1024 * 1024 {
            return Err("module source size limit must be between 1 byte and 1 GiB".into());
        }
        if self.max_source_files == 0 || self.max_source_files > 100_000 {
            return Err("module source file limit must be between 1 and 100000".into());
        }
        if let Some(license) = self
            .allowed_licenses
            .intersection(&self.denied_licenses)
            .next()
        {
            return Err(format!(
                "module license `{license}` cannot be both allowed and denied"
            ));
        }
        Ok(())
    }

    /// Applies the configured SPDX license allow/deny policy.
    ///
    /// An empty allow-list permits any license not explicitly denied. Complex
    /// SPDX expressions remain exact strings; the manifest validator is
    /// responsible for validating their syntax.
    ///
    /// # Errors
    ///
    /// Returns an error when the license is denied or absent from a non-empty
    /// allow-list.
    pub fn check_license(&self, license: &str) -> Result<(), String> {
        if self.denied_licenses.contains(license) {
            return Err(format!("module license `{license}` is denied by policy"));
        }
        if !self.allowed_licenses.is_empty() && !self.allowed_licenses.contains(license) {
            return Err(format!(
                "module license `{license}` is not in the configured allow-list"
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_and_unsafe_code_are_denied_by_default() {
        let policy = SourcePolicy::default();

        assert!(!policy.allow_generated_code);
        assert!(!policy.allow_unsafe_code);
    }

    #[test]
    fn rejects_unbounded_or_empty_policy_limits() {
        let policy = SourcePolicy {
            max_source_bytes: 0,
            ..SourcePolicy::default()
        };
        assert!(policy.validate().is_err());
        let policy = SourcePolicy {
            max_source_files: 100_001,
            ..SourcePolicy::default()
        };
        assert!(policy.validate().is_err());
    }

    #[test]
    fn enforces_license_allow_and_deny_lists() {
        let mut policy = SourcePolicy::default();
        policy.allowed_licenses.insert("MIT".into());
        assert_eq!(policy.check_license("MIT"), Ok(()));
        assert!(policy.check_license("Apache-2.0").is_err());

        policy.denied_licenses.insert("MIT".into());
        assert!(policy.validate().is_err());
    }
}
