use std::path::{Component, Path};

use crate::{Error, Result, SUPPORTED_KERNEL_FEATURES};

const MAX_NAME_LEN: usize = 64;

/// Validates a user-visible OS name that is also safe for generated metadata.
///
/// # Errors
///
/// Returns an error when the name is empty, too long, or contains unsafe characters.
pub fn validate_os_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        return Err(Error::InvalidConfig(format!(
            "OS name must contain 1 to {MAX_NAME_LEN} characters"
        )));
    }
    if name == "." || name == ".." {
        return Err(Error::InvalidConfig("OS name cannot be `.` or `..`".into()));
    }
    if !name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | ' '))
    {
        return Err(Error::InvalidConfig(
            "OS name may contain only ASCII letters, numbers, spaces, `-`, and `_`".into(),
        ));
    }
    if !name
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphanumeric())
    {
        return Err(Error::InvalidConfig(
            "OS name must start with an ASCII letter or number".into(),
        ));
    }
    Ok(())
}

/// Validates a canonical module slug.
///
/// # Errors
///
/// Returns an error when the name is not a safe lowercase slug.
pub fn validate_module_name(name: &str) -> Result<()> {
    validate_slug(name, "module").map_err(Error::InvalidConfig)
}

/// Validates a canonical profile slug.
///
/// # Errors
///
/// Returns an error when the name is not a safe lowercase slug.
pub fn validate_profile_name(name: &str) -> Result<()> {
    validate_slug(name, "profile").map_err(Error::InvalidConfig)
}

/// Validates a dot-separated capability identifier.
///
/// # Errors
///
/// Returns an error when the identifier is not composed of safe lowercase slugs.
pub fn validate_capability_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 128 {
        return Err(Error::InvalidConfig(
            "capability name must contain 1 to 128 characters".into(),
        ));
    }
    if !name.split('.').all(is_slug) || !name.contains('.') {
        return Err(Error::InvalidConfig(format!(
            "capability `{name}` must contain at least two lowercase dot-separated name segments"
        )));
    }
    Ok(())
}

/// Validates a portable relative path without traversal or platform prefixes.
///
/// # Errors
///
/// Returns an error for empty, absolute, non-UTF-8, traversing, or oversized paths.
pub fn validate_safe_relative_path(path: &Path, field: &'static str) -> Result<()> {
    let display = path.to_path_buf();
    if path.as_os_str().is_empty() {
        return Err(unsafe_path(field, display, "path is empty"));
    }
    if path.is_absolute() {
        return Err(unsafe_path(
            field,
            display,
            "absolute paths are not allowed",
        ));
    }
    // `.` is the conventional manifest-relative path for a custom module crate.
    if path == Path::new(".") {
        return Ok(());
    }

    let mut component_count = 0_usize;
    for component in path.components() {
        match component {
            Component::Normal(value) => {
                component_count += 1;
                let value = value.to_str().ok_or_else(|| {
                    unsafe_path(field, display.clone(), "path must be valid UTF-8")
                })?;
                if value.contains('\\') || value.contains(':') {
                    return Err(unsafe_path(
                        field,
                        display,
                        "Windows separators and drive prefixes are not allowed",
                    ));
                }
                if value.chars().any(char::is_control) {
                    return Err(unsafe_path(
                        field,
                        display,
                        "control characters are not allowed",
                    ));
                }
            }
            Component::CurDir => {
                return Err(unsafe_path(
                    field,
                    display,
                    "`.` components are not allowed",
                ));
            }
            Component::ParentDir => {
                return Err(unsafe_path(
                    field,
                    display,
                    "`..` components are not allowed",
                ));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(unsafe_path(field, display, "path must be relative"));
            }
        }
    }

    if component_count > 32 {
        return Err(unsafe_path(
            field,
            display,
            "path contains more than 32 components",
        ));
    }
    if path.as_os_str().len() > 512 {
        return Err(unsafe_path(field, display, "path is longer than 512 bytes"));
    }
    Ok(())
}

pub(crate) fn validate_slug(name: &str, kind: &str) -> std::result::Result<(), String> {
    if name.len() > MAX_NAME_LEN || !is_slug(name) {
        return Err(format!(
            "{kind} name `{name}` must be 1 to {MAX_NAME_LEN} characters, start with a lowercase letter, and contain only lowercase letters, numbers, and `-`"
        ));
    }
    Ok(())
}

pub(crate) fn validate_command_name(name: &str) -> std::result::Result<(), String> {
    validate_slug(name, "shell command")
}

pub(crate) fn validate_feature_name(name: &str) -> std::result::Result<(), String> {
    validate_slug(name, "kernel feature")?;
    if !SUPPORTED_KERNEL_FEATURES.contains(&name) {
        return Err(format!(
            "unsupported kernel feature `{name}`; supported features: {}",
            SUPPORTED_KERNEL_FEATURES.join(", ")
        ));
    }
    Ok(())
}

pub(crate) fn is_slug(value: &str) -> bool {
    value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn unsafe_path(field: &'static str, path: std::path::PathBuf, reason: &str) -> Error {
    Error::UnsafePath {
        field,
        path,
        reason: reason.into(),
    }
}
