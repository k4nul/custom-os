//! Host-side external module source, cache, policy, and lock contracts.

mod cache;
mod hash;
mod inspection;
mod lock;
mod policy;
mod source;

pub use cache::{ModuleCache, default_cache_root};
pub use hash::{TreeDigest, hash_file, hash_tree};
pub use inspection::{PackageContract, ValidatedPackage, inspect_package};
pub use lock::{
    LOCK_FILE, LOCK_SCHEMA_VERSION, LockedDependency, LockedFramework, LockedModule,
    LockedModuleSource, ModuleLock,
};
pub use policy::{DEFAULT_MAX_SOURCE_BYTES, SourcePolicy};
pub use source::{
    GitSelector, GitSource, InstallSource, PathSource, ResolvedPathSource, cache_identity,
    normalize_git_repository, parse_install_source, resolve_path_source,
};
