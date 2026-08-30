use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use semver::{Version, VersionReq};

use crate::SourcePolicy;

const MODULE_SDK_PACKAGE: &str = "custom-os-module-sdk";
const MODULE_SDK_LICENSE: &str = "MIT";

/// Manifest-derived identity and build declarations used to inspect a package.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageContract {
    pub package: String,
    pub version: String,
    pub license: String,
    pub repository: String,
    pub crate_path: PathBuf,
    pub unsafe_allowed: bool,
    pub build_rs: bool,
    pub generated_code: bool,
}

/// Filesystem and Cargo identity returned only after package inspection succeeds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedPackage {
    pub root: PathBuf,
    pub manifest_path: PathBuf,
    pub package: String,
    pub version: String,
}

/// Inspects an unpacked module package without invoking Cargo or fetching dependencies.
///
/// # Errors
///
/// Returns an error when Cargo metadata differs from the supplied contract, build inputs
/// escape the verified source root, or package contents violate source policy.
pub fn inspect_package(
    verified_root: &Path,
    contract: &PackageContract,
    policy: &SourcePolicy,
) -> Result<ValidatedPackage, String> {
    policy.validate()?;
    if contract.generated_code && !policy.allow_generated_code {
        return Err(
            "module contract build.generated_code requires source policy allow_generated_code"
                .into(),
        );
    }
    if contract.unsafe_allowed && !policy.allow_unsafe_code {
        return Err(
            "module contract build.unsafe_allowed requires source policy allow_unsafe_code".into(),
        );
    }
    Version::parse(&contract.version)
        .map_err(|error| format!("module contract version must be valid SemVer: {error}"))?;

    let verified_root = canonical_directory(verified_root, "verified module source root")?;
    validate_crate_path(&contract.crate_path)?;
    let package_root = canonical_contained_directory(
        &verified_root.join(&contract.crate_path),
        &verified_root,
        "module crate",
    )?;
    let manifest_path = canonical_contained_file(
        &package_root.join("Cargo.toml"),
        &verified_root,
        "Cargo manifest",
    )?;
    let manifest = parse_manifest(&manifest_path)?;
    let package = package_table(&manifest, &manifest_path)?;

    let actual_name = required_string(package, "name", &manifest_path)?;
    let actual_version = required_string(package, "version", &manifest_path)?;
    let actual_license = required_string(package, "license", &manifest_path)?;
    let actual_repository = required_string(package, "repository", &manifest_path)?;
    require_equal("package.name", actual_name, &contract.package)?;
    require_equal("package.version", actual_version, &contract.version)?;
    require_equal("package.license", actual_license, &contract.license)?;
    require_equal(
        "package.repository",
        actual_repository,
        &contract.repository,
    )?;
    Version::parse(actual_version)
        .map_err(|error| format!("Cargo package version `{actual_version}` is invalid: {error}"))?;
    policy.check_license(actual_license)?;

    if package.contains_key("workspace") {
        return Err("Cargo package cannot select an external workspace".into());
    }

    enforce_package_policy(
        &manifest,
        &manifest_path,
        &package_root,
        &verified_root,
        policy,
        Some(contract),
    )?;

    let lib_path = enforce_crate_attributes(
        &manifest,
        &package_root,
        &verified_root,
        contract.unsafe_allowed,
    )?;
    let generated_code = package_includes_generated_code(&package_root)?;
    if generated_code != contract.generated_code {
        return Err(format!(
            "build.generated_code declares {}, but crate root {} {} generated Rust from OUT_DIR",
            contract.generated_code,
            lib_path.display(),
            if generated_code {
                "includes"
            } else {
                "does not include"
            }
        ));
    }

    let mut visited = BTreeSet::from([manifest_path.clone()]);
    inspect_dependencies(
        &manifest,
        &manifest_path,
        &package_root,
        &verified_root,
        policy,
        contract.unsafe_allowed,
        contract.generated_code,
        &mut visited,
    )?;

    Ok(ValidatedPackage {
        root: package_root,
        manifest_path,
        package: actual_name.to_owned(),
        version: actual_version.to_owned(),
    })
}

fn validate_crate_path(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err("module crate_path must be a non-empty relative path".into());
    }
    for component in path.components() {
        if !matches!(component, Component::CurDir | Component::Normal(_)) {
            return Err(format!(
                "module crate_path {} cannot contain parent, root, or platform-prefix components",
                path.display()
            ));
        }
    }
    Ok(())
}

fn parse_manifest(path: &Path) -> Result<toml::Value, String> {
    let source = fs::read_to_string(path)
        .map_err(|error| format!("cannot read Cargo manifest {}: {error}", path.display()))?;
    let manifest = toml::from_str::<toml::Value>(&source)
        .map_err(|error| format!("invalid Cargo manifest {}: {error}", path.display()))?;
    manifest
        .as_table()
        .ok_or_else(|| format!("Cargo manifest {} must contain a table", path.display()))?;
    Ok(manifest)
}

fn package_table<'a>(manifest: &'a toml::Value, path: &Path) -> Result<&'a toml::Table, String> {
    manifest
        .get("package")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| format!("Cargo manifest {} must contain [package]", path.display()))
}

fn required_string<'a>(
    table: &'a toml::Table,
    field: &str,
    path: &Path,
) -> Result<&'a str, String> {
    table
        .get(field)
        .and_then(toml::Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            format!(
                "Cargo manifest {} must declare package.{field} as a non-empty string",
                path.display()
            )
        })
}

fn require_equal(field: &str, actual: &str, expected: &str) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "{field} is `{actual}` in Cargo.toml but `{expected}` in the module manifest"
        ))
    }
}

fn enforce_package_policy(
    manifest: &toml::Value,
    manifest_path: &Path,
    package_root: &Path,
    verified_root: &Path,
    policy: &SourcePolicy,
    contract: Option<&PackageContract>,
) -> Result<(), String> {
    let package = package_table(manifest, manifest_path)?;
    if let Some(links) = package.get("links") {
        let links = links
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                format!(
                    "Cargo manifest {} has an invalid package.links value",
                    manifest_path.display()
                )
            })?;
        if !policy.allow_native_dependencies {
            return Err(format!(
                "Cargo package {} declares native links `{links}`, which source policy forbids",
                manifest_path.display()
            ));
        }
    }

    if lib_is_proc_macro(manifest, manifest_path)? && !policy.allow_proc_macros {
        return Err(format!(
            "Cargo package {} is a proc-macro crate, which source policy forbids",
            manifest_path.display()
        ));
    }

    let build_script = resolve_build_script(package, package_root, verified_root)?;
    if let Some(contract) = contract
        && build_script.is_some() != contract.build_rs
    {
        return Err(format!(
            "build.build_rs declares {}, but Cargo package {} {} a build script",
            contract.build_rs,
            manifest_path.display(),
            if build_script.is_some() {
                "uses"
            } else {
                "does not use"
            }
        ));
    }
    if build_script.is_some() && !policy.allow_build_scripts {
        return Err(format!(
            "Cargo package {} uses a build script, which source policy forbids",
            manifest_path.display()
        ));
    }
    if !policy.allow_build_scripts && has_build_dependencies(manifest, manifest_path)? {
        return Err(format!(
            "Cargo package {} declares build dependencies, which source policy forbids",
            manifest_path.display()
        ));
    }
    Ok(())
}

fn lib_is_proc_macro(manifest: &toml::Value, path: &Path) -> Result<bool, String> {
    let Some(lib) = manifest.get("lib") else {
        return Ok(false);
    };
    let lib = lib
        .as_table()
        .ok_or_else(|| format!("Cargo manifest {} has invalid [lib]", path.display()))?;
    lib.get("proc-macro").map_or(Ok(false), |value| {
        value.as_bool().ok_or_else(|| {
            format!(
                "Cargo manifest {} has non-boolean lib.proc-macro",
                path.display()
            )
        })
    })
}

fn resolve_build_script(
    package: &toml::Table,
    package_root: &Path,
    verified_root: &Path,
) -> Result<Option<PathBuf>, String> {
    match package.get("build") {
        Some(toml::Value::Boolean(false)) => Ok(None),
        Some(toml::Value::Boolean(true)) => canonical_contained_file(
            &package_root.join("build.rs"),
            verified_root,
            "Cargo build script",
        )
        .map(Some),
        Some(toml::Value::String(path)) => {
            if path.is_empty() {
                return Err("package.build cannot be empty".into());
            }
            canonical_contained_file(
                &package_root.join(path),
                verified_root,
                "Cargo build script",
            )
            .map(Some)
        }
        Some(_) => Err("package.build must be a boolean or relative path string".into()),
        None => optional_regular_file(
            &package_root.join("build.rs"),
            verified_root,
            "Cargo build script",
        ),
    }
}

fn resolve_lib_path(
    manifest: &toml::Value,
    package_root: &Path,
    verified_root: &Path,
) -> Result<PathBuf, String> {
    let relative = match manifest.get("lib") {
        Some(value) => value
            .as_table()
            .ok_or_else(|| "Cargo [lib] must be a table".to_owned())?
            .get("path")
            .map_or(Ok("src/lib.rs"), |path| {
                path.as_str()
                    .filter(|path| !path.is_empty())
                    .ok_or_else(|| "Cargo lib.path must be a non-empty string".to_owned())
            })?,
        None => "src/lib.rs",
    };
    canonical_contained_file(
        &package_root.join(relative),
        verified_root,
        "Cargo library crate root",
    )
}

fn enforce_crate_attributes(
    manifest: &toml::Value,
    package_root: &Path,
    verified_root: &Path,
    unsafe_allowed: bool,
) -> Result<PathBuf, String> {
    let lib_path = resolve_lib_path(manifest, package_root, verified_root)?;
    let source = fs::read_to_string(&lib_path)
        .map_err(|error| format!("cannot read crate root {}: {error}", lib_path.display()))?;
    let crate_attributes = leading_crate_attributes(&source);
    if crate_attributes.first().copied() != Some("#![no_std]") {
        return Err(format!(
            "crate root {} must begin with `#![no_std]`",
            lib_path.display()
        ));
    }
    if !unsafe_allowed && crate_attributes.get(1).copied() != Some("#![forbid(unsafe_code)]") {
        return Err(format!(
            "crate root {} must declare `#![forbid(unsafe_code)]` immediately after `#![no_std]` when unsafe code is disallowed",
            lib_path.display()
        ));
    }
    Ok(lib_path)
}

/// Applies the root module's source contract to a contained path dependency.
///
/// A dependency has no separate module contract, so it must remain `no_std`, inherits the
/// root's unsafe-code allowance, and may include generated Rust only when the root declares
/// generated code.
fn enforce_dependency_source_contract(
    manifest: &toml::Value,
    package_root: &Path,
    verified_root: &Path,
    unsafe_allowed: bool,
    generated_code_allowed: bool,
) -> Result<(), String> {
    let lib_path = enforce_crate_attributes(manifest, package_root, verified_root, unsafe_allowed)?;
    if !generated_code_allowed && package_includes_generated_code(package_root)? {
        return Err(format!(
            "path dependency crate root {} includes generated Rust from OUT_DIR, but the root module contract forbids generated code",
            lib_path.display()
        ));
    }
    Ok(())
}

fn has_build_dependencies(manifest: &toml::Value, path: &Path) -> Result<bool, String> {
    if dependency_table(manifest, "build-dependencies", path)?
        .is_some_and(|table| !table.is_empty())
    {
        return Ok(true);
    }
    let Some(targets) = manifest.get("target") else {
        return Ok(false);
    };
    let targets = targets
        .as_table()
        .ok_or_else(|| format!("Cargo manifest {} has invalid [target]", path.display()))?;
    for target in targets.values() {
        let target = target.as_table().ok_or_else(|| {
            format!(
                "Cargo manifest {} has an invalid target table",
                path.display()
            )
        })?;
        if dependency_table_value(target, "build-dependencies", path)?
            .is_some_and(|table| !table.is_empty())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[allow(
    clippy::too_many_arguments,
    reason = "recursive inspection carries source containment, policy, and inherited contract state"
)]
fn inspect_dependencies(
    manifest: &toml::Value,
    manifest_path: &Path,
    package_root: &Path,
    verified_root: &Path,
    policy: &SourcePolicy,
    unsafe_allowed: bool,
    generated_code_allowed: bool,
    visited: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(dependencies) = dependency_table(manifest, section, manifest_path)? {
            inspect_dependency_table(
                dependencies,
                section,
                manifest_path,
                package_root,
                verified_root,
                policy,
                unsafe_allowed,
                generated_code_allowed,
                visited,
            )?;
        }
    }

    if let Some(targets) = manifest.get("target") {
        let targets = targets.as_table().ok_or_else(|| {
            format!(
                "Cargo manifest {} has invalid [target]",
                manifest_path.display()
            )
        })?;
        for (target_name, target) in targets {
            let target = target.as_table().ok_or_else(|| {
                format!(
                    "Cargo manifest {} has invalid target `{target_name}`",
                    manifest_path.display()
                )
            })?;
            for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if let Some(dependencies) = dependency_table_value(target, section, manifest_path)?
                {
                    inspect_dependency_table(
                        dependencies,
                        section,
                        manifest_path,
                        package_root,
                        verified_root,
                        policy,
                        unsafe_allowed,
                        generated_code_allowed,
                        visited,
                    )?;
                }
            }
        }
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "one dependency transaction validates its declaration, identity, policy, and source"
)]
fn inspect_dependency_table(
    dependencies: &toml::Table,
    section: &str,
    manifest_path: &Path,
    package_root: &Path,
    verified_root: &Path,
    policy: &SourcePolicy,
    unsafe_allowed: bool,
    generated_code_allowed: bool,
    visited: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    for (dependency_name, specification) in dependencies {
        if section == "build-dependencies" && !policy.allow_build_scripts {
            return Err(format!(
                "Cargo package {} declares build dependency `{dependency_name}`, which source policy forbids",
                manifest_path.display()
            ));
        }
        let Some(table) = specification.as_table() else {
            inspect_unavailable_dependency(dependency_name, specification, policy)?;
            continue;
        };
        if table.contains_key("workspace") {
            return Err(format!(
                "dependency `{dependency_name}` in {} cannot inherit from a Cargo workspace",
                manifest_path.display()
            ));
        }
        let Some(path) = table.get("path") else {
            inspect_unavailable_dependency(dependency_name, specification, policy)?;
            continue;
        };
        let path = path
            .as_str()
            .filter(|path| !path.is_empty())
            .ok_or_else(|| {
                format!(
                    "path dependency `{dependency_name}` in {} must use a non-empty string path",
                    manifest_path.display()
                )
            })?;
        if table.contains_key("git") || table.contains_key("registry") {
            return Err(format!(
                "path dependency `{dependency_name}` in {} cannot also select git or registry",
                manifest_path.display()
            ));
        }
        let dependency_root = canonical_contained_directory(
            &package_root.join(path),
            verified_root,
            &format!("path dependency `{dependency_name}`"),
        )?;
        let dependency_manifest_path = canonical_contained_file(
            &dependency_root.join("Cargo.toml"),
            verified_root,
            &format!("path dependency `{dependency_name}` Cargo manifest"),
        )?;
        let dependency_manifest = parse_manifest(&dependency_manifest_path)?;
        let dependency_package = package_table(&dependency_manifest, &dependency_manifest_path)?;
        if dependency_package.contains_key("workspace") {
            return Err(format!(
                "path dependency `{dependency_name}` cannot select an external Cargo workspace"
            ));
        }
        let actual_name = required_string(dependency_package, "name", &dependency_manifest_path)?;
        let expected_name = table
            .get("package")
            .map_or(Ok(dependency_name.as_str()), |value| {
                value
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| {
                        format!("dependency `{dependency_name}` has an invalid package rename")
                    })
            })?;
        if actual_name != expected_name {
            return Err(format!(
                "path dependency `{dependency_name}` resolves to package `{actual_name}`, expected `{expected_name}`"
            ));
        }
        let actual_license =
            required_string(dependency_package, "license", &dependency_manifest_path)?;
        policy.check_license(actual_license)?;

        if !visited.insert(dependency_manifest_path.clone()) {
            continue;
        }
        enforce_package_policy(
            &dependency_manifest,
            &dependency_manifest_path,
            &dependency_root,
            verified_root,
            policy,
            None,
        )?;
        enforce_dependency_source_contract(
            &dependency_manifest,
            &dependency_root,
            verified_root,
            unsafe_allowed,
            generated_code_allowed,
        )?;
        inspect_dependencies(
            &dependency_manifest,
            &dependency_manifest_path,
            &dependency_root,
            verified_root,
            policy,
            unsafe_allowed,
            generated_code_allowed,
            visited,
        )?;
    }
    Ok(())
}

fn inspect_unavailable_dependency(
    dependency_name: &str,
    specification: &toml::Value,
    policy: &SourcePolicy,
) -> Result<(), String> {
    if let Some(requirement) = canonical_sdk_version_requirement(dependency_name, specification) {
        VersionReq::parse(requirement).map_err(|error| {
            format!(
                "canonical SDK dependency `{dependency_name}` has invalid version requirement `{requirement}`: {error}"
            )
        })?;
        if !policy.allow_unlocked_builds && !is_exact_version_requirement(requirement) {
            return Err(format!(
                "canonical SDK dependency `{dependency_name}` must use an exact `=x.y.z` version requirement when unlocked builds are forbidden"
            ));
        }
        policy.check_license(MODULE_SDK_LICENSE)?;
        return Ok(());
    }
    Err(format!(
        "dependency `{dependency_name}` is not a contained path dependency, so its build-script, license, proc-macro, and native-link policy cannot be inspected"
    ))
}

fn canonical_sdk_version_requirement<'a>(
    name: &str,
    specification: &'a toml::Value,
) -> Option<&'a str> {
    match specification {
        toml::Value::String(version) => {
            (name == MODULE_SDK_PACKAGE && !version.is_empty()).then_some(version.as_str())
        }
        toml::Value::Table(table) => {
            let package = match table.get("package") {
                Some(package) => package.as_str()?,
                None => name,
            };
            (package == MODULE_SDK_PACKAGE
                && !table.contains_key("path")
                && !table.contains_key("git")
                && !table.contains_key("registry")
                && !table.contains_key("workspace"))
            .then(|| {
                table
                    .get("version")
                    .and_then(toml::Value::as_str)
                    .filter(|version| !version.is_empty())
            })
            .flatten()
        }
        _ => None,
    }
}

fn is_exact_version_requirement(requirement: &str) -> bool {
    requirement
        .strip_prefix('=')
        .is_some_and(|version| Version::parse(version).is_ok())
}

fn dependency_table<'a>(
    manifest: &'a toml::Value,
    section: &str,
    path: &Path,
) -> Result<Option<&'a toml::Table>, String> {
    manifest
        .get(section)
        .map(|value| {
            value
                .as_table()
                .ok_or_else(|| format!("Cargo manifest {} has invalid [{section}]", path.display()))
        })
        .transpose()
}

fn dependency_table_value<'a>(
    table: &'a toml::Table,
    section: &str,
    path: &Path,
) -> Result<Option<&'a toml::Table>, String> {
    table
        .get(section)
        .map(|value| {
            value.as_table().ok_or_else(|| {
                format!(
                    "Cargo manifest {} has invalid target [{section}]",
                    path.display()
                )
            })
        })
        .transpose()
}

fn leading_crate_attributes(source: &str) -> Vec<&str> {
    source
        .strip_prefix('\u{feff}')
        .unwrap_or(source)
        .lines()
        .map(str::trim)
        .skip_while(|line| line.is_empty())
        .take_while(|line| line.starts_with("#![") && line.ends_with(']'))
        .collect()
}

fn includes_generated_code(source: &str) -> bool {
    let compact = source
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect::<String>();
    compact.contains("\"OUT_DIR\"")
        && ["include!(", "include_bytes!(", "include_str!("]
            .iter()
            .any(|invocation| compact.contains(invocation))
}

fn package_includes_generated_code(package_root: &Path) -> Result<bool, String> {
    inspect_generated_code_directory(package_root, package_root, 0)
}

fn inspect_generated_code_directory(
    package_root: &Path,
    directory: &Path,
    depth: usize,
) -> Result<bool, String> {
    if depth > 32 {
        return Err(format!(
            "Rust source below {} exceeds the maximum inspection depth",
            package_root.display()
        ));
    }
    let entries = fs::read_dir(directory).map_err(|error| {
        format!(
            "cannot inspect Rust sources in {}: {error}",
            directory.display()
        )
    })?;
    for entry in entries {
        let path = entry
            .map_err(|error| {
                format!(
                    "cannot inspect Rust sources in {}: {error}",
                    directory.display()
                )
            })?
            .path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect Rust source {}: {error}", path.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "Rust source entry {} must not be a symlink",
                path.display()
            ));
        }
        if metadata.is_dir() {
            let name = path.file_name().and_then(|name| name.to_str());
            if matches!(name, Some(".custom-os" | ".git" | "target")) {
                continue;
            }
            if path != package_root && path.join("Cargo.toml").is_file() {
                continue;
            }
            if inspect_generated_code_directory(package_root, &path, depth + 1)? {
                return Ok(true);
            }
        } else if metadata.is_file() && path.extension().is_some_and(|extension| extension == "rs")
        {
            let source = fs::read_to_string(&path)
                .map_err(|error| format!("cannot read Rust source {}: {error}", path.display()))?;
            if includes_generated_code(&source) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn canonical_directory(path: &Path, label: &str) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect {label} {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "{label} {} must be a non-symlink directory",
            path.display()
        ));
    }
    fs::canonicalize(path)
        .map_err(|error| format!("cannot canonicalize {label} {}: {error}", path.display()))
}

fn canonical_contained_directory(
    path: &Path,
    verified_root: &Path,
    label: &str,
) -> Result<PathBuf, String> {
    let path = canonical_directory(path, label)?;
    require_containment(&path, verified_root, label)?;
    Ok(path)
}

fn canonical_contained_file(
    path: &Path,
    verified_root: &Path,
    label: &str,
) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect {label} {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "{label} {} must be a regular non-symlink file",
            path.display()
        ));
    }
    let path = fs::canonicalize(path)
        .map_err(|error| format!("cannot canonicalize {label} {}: {error}", path.display()))?;
    require_containment(&path, verified_root, label)?;
    Ok(path)
}

fn optional_regular_file(
    path: &Path,
    verified_root: &Path,
    label: &str,
) -> Result<Option<PathBuf>, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => canonical_contained_file(path, verified_root, label).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "cannot inspect {label} {}: {error}",
            path.display()
        )),
    }
}

fn require_containment(path: &Path, verified_root: &Path, label: &str) -> Result<(), String> {
    let relative = path.strip_prefix(verified_root).map_err(|_| {
        format!(
            "{label} {} escapes verified source root {}",
            path.display(),
            verified_root.display()
        )
    })?;
    if relative.components().any(
        |component| matches!(component, Component::Normal(value) if value == std::ffi::OsStr::new(".git")),
    ) {
        return Err(format!(
            "{label} {} cannot use Git administration data as a build input",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_named_package(
        root: &Path,
        name: &str,
        package_extra: &str,
        manifest_extra: &str,
        source: &str,
    ) {
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"1.2.3\"\nlicense = \"MIT\"\nrepository = \"https://example.com/demo\"\nedition = \"2024\"\n{package_extra}\n[lib]\npath = \"src/lib.rs\"\n{manifest_extra}\n"
            ),
        )
        .unwrap();
        fs::write(root.join("src/lib.rs"), source).unwrap();
    }

    fn write_package(root: &Path, package_extra: &str, manifest_extra: &str, source: &str) {
        write_named_package(root, "demo", package_extra, manifest_extra, source);
    }

    fn replace_package_license(root: &Path, license: Option<&str>) {
        let manifest_path = root.join("Cargo.toml");
        let manifest = fs::read_to_string(&manifest_path).unwrap();
        let declaration = "license = \"MIT\"\n";
        assert!(manifest.contains(declaration));
        let replacement =
            license.map_or_else(String::new, |license| format!("license = \"{license}\"\n"));
        fs::write(
            manifest_path,
            manifest.replacen(declaration, &replacement, 1),
        )
        .unwrap();
    }

    fn write_module_with_path_dependency(root: &Path, dependency_source: &str) -> PathBuf {
        let dependency = root.join("deps/helper");
        write_package(
            root,
            "",
            "\n[dependencies]\nhelper = { path = \"deps/helper\" }",
            safe_source(),
        );
        write_named_package(&dependency, "helper", "", "", dependency_source);
        dependency
    }

    fn contract() -> PackageContract {
        PackageContract {
            package: "demo".into(),
            version: "1.2.3".into(),
            license: "MIT".into(),
            repository: "https://example.com/demo".into(),
            crate_path: PathBuf::from("."),
            unsafe_allowed: false,
            build_rs: false,
            generated_code: false,
        }
    }

    fn safe_source() -> &'static str {
        "#![no_std]\n#![forbid(unsafe_code)]\npub fn register() {}\n"
    }

    #[test]
    fn accepts_matching_contained_package() {
        let temp = tempfile::tempdir().unwrap();
        write_package(temp.path(), "", "", safe_source());

        let validated =
            inspect_package(temp.path(), &contract(), &SourcePolicy::default()).unwrap();
        assert_eq!(validated.root, fs::canonicalize(temp.path()).unwrap());
        assert_eq!(validated.package, "demo");
        assert_eq!(validated.version, "1.2.3");
    }

    #[test]
    fn contract_code_capabilities_require_corresponding_policy() {
        let generated = tempfile::tempdir().unwrap();
        write_package(
            generated.path(),
            "",
            "",
            "#![no_std]\n#![forbid(unsafe_code)]\ninclude!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));\n",
        );
        let mut generated_contract = contract();
        generated_contract.generated_code = true;
        assert_eq!(
            inspect_package(
                generated.path(),
                &generated_contract,
                &SourcePolicy::default()
            )
            .unwrap_err(),
            "module contract build.generated_code requires source policy allow_generated_code"
        );
        inspect_package(
            generated.path(),
            &generated_contract,
            &SourcePolicy {
                allow_generated_code: true,
                ..SourcePolicy::default()
            },
        )
        .unwrap();

        let unsafe_code = tempfile::tempdir().unwrap();
        write_package(
            unsafe_code.path(),
            "",
            "",
            "#![no_std]\npub unsafe fn register() {}\n",
        );
        let mut unsafe_contract = contract();
        unsafe_contract.unsafe_allowed = true;
        assert_eq!(
            inspect_package(
                unsafe_code.path(),
                &unsafe_contract,
                &SourcePolicy::default()
            )
            .unwrap_err(),
            "module contract build.unsafe_allowed requires source policy allow_unsafe_code"
        );
        inspect_package(
            unsafe_code.path(),
            &unsafe_contract,
            &SourcePolicy {
                allow_unsafe_code: true,
                ..SourcePolicy::default()
            },
        )
        .unwrap();
    }

    #[test]
    fn rejects_identity_license_and_source_attribute_mismatches() {
        let temp = tempfile::tempdir().unwrap();
        write_package(temp.path(), "", "", "#![no_std]\npub fn register() {}\n");
        let mut mismatched = contract();
        mismatched.repository = "https://example.com/other".into();
        assert!(
            inspect_package(temp.path(), &mismatched, &SourcePolicy::default())
                .unwrap_err()
                .contains("package.repository")
        );

        let mut policy = SourcePolicy::default();
        policy.denied_licenses.insert("MIT".into());
        assert!(inspect_package(temp.path(), &contract(), &policy).is_err());

        assert!(
            inspect_package(
                temp.path(),
                &contract(),
                &SourcePolicy {
                    allow_unsafe_code: true,
                    ..SourcePolicy::default()
                }
            )
            .unwrap_err()
            .contains("forbid(unsafe_code)")
        );
    }

    #[test]
    fn comments_cannot_spoof_required_crate_attributes() {
        let temp = tempfile::tempdir().unwrap();
        write_package(
            temp.path(),
            "",
            "",
            "/*\n#![no_std]\n#![forbid(unsafe_code)]\n*/\npub unsafe fn bypass() {}\n",
        );
        assert!(
            inspect_package(temp.path(), &contract(), &SourcePolicy::default())
                .unwrap_err()
                .contains("must begin with `#![no_std]`")
        );
    }

    #[test]
    fn rejects_undeclared_build_inputs_and_generated_code() {
        let temp = tempfile::tempdir().unwrap();
        write_package(temp.path(), "", "", safe_source());
        fs::write(temp.path().join("build.rs"), "fn main() {}\n").unwrap();
        let policy = SourcePolicy {
            allow_build_scripts: true,
            ..SourcePolicy::default()
        };
        assert!(
            inspect_package(temp.path(), &contract(), &policy)
                .unwrap_err()
                .contains("build.build_rs")
        );

        fs::remove_file(temp.path().join("build.rs")).unwrap();
        fs::write(
            temp.path().join("src/lib.rs"),
            "#![no_std]\n#![forbid(unsafe_code)]\nmod generated;\n",
        )
        .unwrap();
        fs::write(
            temp.path().join("src/generated.rs"),
            "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));\n",
        )
        .unwrap();
        assert!(
            inspect_package(
                temp.path(),
                &contract(),
                &SourcePolicy {
                    allow_generated_code: true,
                    ..SourcePolicy::default()
                }
            )
            .unwrap_err()
            .contains("build.generated_code")
        );
    }

    #[test]
    fn rejects_build_dependencies_proc_macros_and_native_links_by_policy() {
        let temp = tempfile::tempdir().unwrap();
        write_package(
            temp.path(),
            "",
            "proc-macro = true\n\n[build-dependencies]\ncustom-os-module-sdk = \"1\"",
            safe_source(),
        );
        assert!(
            inspect_package(temp.path(), &contract(), &SourcePolicy::default())
                .unwrap_err()
                .contains("proc-macro")
        );

        let native = tempfile::tempdir().unwrap();
        write_package(native.path(), "links = \"native-demo\"", "", safe_source());
        assert!(
            inspect_package(native.path(), &contract(), &SourcePolicy::default())
                .unwrap_err()
                .contains("native links")
        );

        let build_dependency = tempfile::tempdir().unwrap();
        write_package(
            build_dependency.path(),
            "build = false",
            "\n[build-dependencies]\ncustom-os-module-sdk = \"1\"",
            safe_source(),
        );
        assert!(
            inspect_package(
                build_dependency.path(),
                &contract(),
                &SourcePolicy::default()
            )
            .unwrap_err()
            .contains("build dependencies")
        );
    }

    #[test]
    fn recursively_rejects_path_dependency_escape() {
        let temp = tempfile::tempdir().unwrap();
        let module = temp.path().join("module");
        let helper = module.join("deps/helper");
        let outside = temp.path().join("outside");
        write_package(
            &module,
            "",
            "\n[dependencies]\nhelper = { path = \"deps/helper\" }",
            safe_source(),
        );
        write_named_package(
            &helper,
            "helper",
            "",
            "\n[dependencies]\noutside = { path = \"../../../outside\" }",
            safe_source(),
        );
        write_named_package(&outside, "outside", "", "", safe_source());

        assert!(
            inspect_package(&module, &contract(), &SourcePolicy::default())
                .unwrap_err()
                .contains("escapes verified source root")
        );
    }

    #[test]
    fn recursively_enforces_path_dependency_license_policy() {
        let missing = tempfile::tempdir().unwrap();
        let dependency = write_module_with_path_dependency(missing.path(), safe_source());
        replace_package_license(&dependency, None);
        assert!(
            inspect_package(missing.path(), &contract(), &SourcePolicy::default())
                .unwrap_err()
                .contains("package.license")
        );

        let denied = tempfile::tempdir().unwrap();
        let helper = write_module_with_path_dependency(denied.path(), safe_source());
        let leaf = denied.path().join("deps/leaf");
        write_named_package(
            &helper,
            "helper",
            "",
            "\n[dependencies]\nleaf = { path = \"../leaf\" }",
            safe_source(),
        );
        write_named_package(&leaf, "leaf", "", "", safe_source());
        replace_package_license(&leaf, Some("Apache-2.0"));
        let mut policy = SourcePolicy::default();
        policy.denied_licenses.insert("Apache-2.0".into());
        assert!(
            inspect_package(denied.path(), &contract(), &policy)
                .unwrap_err()
                .contains("Apache-2.0")
        );
    }

    #[test]
    fn recursively_enforces_path_dependency_source_contract() {
        let std_dependency = tempfile::tempdir().unwrap();
        write_module_with_path_dependency(std_dependency.path(), "pub fn helper() {}\n");
        assert!(
            inspect_package(std_dependency.path(), &contract(), &SourcePolicy::default())
                .unwrap_err()
                .contains("must begin with `#![no_std]`")
        );

        let unsafe_dependency = tempfile::tempdir().unwrap();
        let helper = write_module_with_path_dependency(unsafe_dependency.path(), safe_source());
        let leaf = unsafe_dependency.path().join("deps/leaf");
        write_named_package(
            &helper,
            "helper",
            "",
            "\n[dependencies]\nleaf = { path = \"../leaf\" }",
            safe_source(),
        );
        write_named_package(&leaf, "leaf", "", "", "#![no_std]\npub fn helper() {}\n");
        assert!(
            inspect_package(
                unsafe_dependency.path(),
                &contract(),
                &SourcePolicy::default()
            )
            .unwrap_err()
            .contains("forbid(unsafe_code)")
        );

        let generated_dependency = tempfile::tempdir().unwrap();
        write_module_with_path_dependency(
            generated_dependency.path(),
            "#![no_std]\n#![forbid(unsafe_code)]\ninclude!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));\n",
        );
        assert!(
            inspect_package(
                generated_dependency.path(),
                &contract(),
                &SourcePolicy::default()
            )
            .unwrap_err()
            .contains("root module contract forbids generated code")
        );

        let allowed = tempfile::tempdir().unwrap();
        write_module_with_path_dependency(
            allowed.path(),
            "#![no_std]\ninclude!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));\n",
        );
        fs::write(
            allowed.path().join("src/lib.rs"),
            "#![no_std]\ninclude!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));\n",
        )
        .unwrap();
        let mut permissive_contract = contract();
        permissive_contract.unsafe_allowed = true;
        permissive_contract.generated_code = true;
        inspect_package(
            allowed.path(),
            &permissive_contract,
            &SourcePolicy {
                allow_generated_code: true,
                allow_unsafe_code: true,
                ..SourcePolicy::default()
            },
        )
        .unwrap();
    }

    #[test]
    fn rejects_path_dependencies_below_git_administration_data() {
        let temp = tempfile::tempdir().unwrap();
        let module = temp.path().join("module");
        let hidden = module.join(".git/dependency");
        write_package(
            &module,
            "",
            "\n[dependencies]\nhidden = { path = \".git/dependency\" }",
            safe_source(),
        );
        write_named_package(&hidden, "hidden", "", "", safe_source());
        assert!(
            inspect_package(&module, &contract(), &SourcePolicy::default())
                .unwrap_err()
                .contains("Git administration data")
        );
    }

    #[test]
    fn rejects_uninspectable_dependencies_but_allows_canonical_sdk() {
        let temp = tempfile::tempdir().unwrap();
        write_package(
            temp.path(),
            "",
            "\n[dependencies]\nserde = \"1\"",
            safe_source(),
        );
        let fully_permissive = SourcePolicy {
            allow_network: true,
            allow_build_scripts: true,
            allow_generated_code: true,
            allow_unsafe_code: true,
            allow_proc_macros: true,
            allow_native_dependencies: true,
            allow_unlocked_builds: true,
            ..SourcePolicy::default()
        };
        assert!(
            inspect_package(temp.path(), &contract(), &fully_permissive)
                .unwrap_err()
                .contains("cannot be inspected")
        );

        let git = tempfile::tempdir().unwrap();
        write_package(
            git.path(),
            "",
            "\n[dependencies]\nhelper = { git = \"https://example.com/helper.git\", rev = \"0123456789012345678901234567890123456789\" }",
            safe_source(),
        );
        assert!(
            inspect_package(git.path(), &contract(), &fully_permissive)
                .unwrap_err()
                .contains("cannot be inspected")
        );

        let sdk = tempfile::tempdir().unwrap();
        write_package(
            sdk.path(),
            "",
            "\n[dependencies]\ncustom-os-module-sdk = \"=0.2.0\"",
            safe_source(),
        );
        let offline = SourcePolicy {
            allow_network: false,
            ..SourcePolicy::default()
        };
        inspect_package(sdk.path(), &contract(), &offline).unwrap();
    }

    #[test]
    fn canonical_sdk_honors_unlocked_and_license_policy() {
        let unlocked = tempfile::tempdir().unwrap();
        write_package(
            unlocked.path(),
            "",
            "\n[dependencies]\ncustom-os-module-sdk = \"1\"",
            safe_source(),
        );
        assert!(
            inspect_package(unlocked.path(), &contract(), &SourcePolicy::default())
                .unwrap_err()
                .contains("exact `=x.y.z`")
        );
        let allow_unlocked = SourcePolicy {
            allow_unlocked_builds: true,
            ..SourcePolicy::default()
        };
        inspect_package(unlocked.path(), &contract(), &allow_unlocked).unwrap();

        let invalid = tempfile::tempdir().unwrap();
        write_package(
            invalid.path(),
            "",
            "\n[dependencies]\ncustom-os-module-sdk = \"not-semver\"",
            safe_source(),
        );
        assert!(
            inspect_package(invalid.path(), &contract(), &allow_unlocked)
                .unwrap_err()
                .contains("invalid version requirement")
        );

        let denied = tempfile::tempdir().unwrap();
        write_package(
            denied.path(),
            "",
            "\n[dependencies]\ncustom-os-module-sdk = \"=0.2.0\"",
            safe_source(),
        );
        replace_package_license(denied.path(), Some("Apache-2.0"));
        let mut apache_contract = contract();
        apache_contract.license = "Apache-2.0".into();
        let mut policy = SourcePolicy::default();
        policy.denied_licenses.insert(MODULE_SDK_LICENSE.into());
        assert!(
            inspect_package(denied.path(), &apache_contract, &policy)
                .unwrap_err()
                .contains("module license `MIT` is denied")
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_library_file() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        write_package(temp.path(), "", "", safe_source());
        let outside = temp.path().join("outside.rs");
        fs::write(&outside, safe_source()).unwrap();
        fs::remove_file(temp.path().join("src/lib.rs")).unwrap();
        symlink(&outside, temp.path().join("src/lib.rs")).unwrap();

        assert!(
            inspect_package(temp.path(), &contract(), &SourcePolicy::default())
                .unwrap_err()
                .contains("non-symlink file")
        );
    }
}
