//! Build-time version, release channel, and commit metadata injection for `m3-core`.

use std::env;

fn main() -> Result<(), String> {
    println!("cargo:rerun-if-env-changed=M3_BUILD_VERSION");
    println!("cargo:rerun-if-env-changed=M3_BUILD_CHANNEL");
    println!("cargo:rerun-if-env-changed=M3_BUILD_COMMIT");

    let Ok(pkg_version) = env::var("CARGO_PKG_VERSION") else {
        return Err("CARGO_PKG_VERSION must be set by Cargo".to_owned());
    };

    let version = match env::var("M3_BUILD_VERSION") {
        Ok(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                pkg_version
            } else {
                validate_semver(trimmed)?;
                trimmed.to_string()
            }
        }
        Err(env::VarError::NotPresent) => pkg_version,
        Err(err) => return Err(format!("failed to read M3_BUILD_VERSION: {err}")),
    };

    let channel = match env::var("M3_BUILD_CHANNEL") {
        Ok(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                "stable"
            } else {
                match trimmed {
                    "stable" => "stable",
                    "beta" => "beta",
                    other => {
                        return Err(format!(
                            "invalid M3_BUILD_CHANNEL `{other}`; expected `stable` or `beta`"
                        ));
                    }
                }
            }
        }
        Err(env::VarError::NotPresent) => "stable",
        Err(err) => return Err(format!("failed to read M3_BUILD_CHANNEL: {err}")),
    };

    let commit = match env::var("M3_BUILD_COMMIT") {
        Ok(raw) => {
            let trimmed = raw.trim();
            if trimmed.chars().any(char::is_whitespace) {
                return Err(format!(
                    "M3_BUILD_COMMIT must not contain whitespace: `{trimmed}`"
                ));
            }
            trimmed.to_string()
        }
        Err(env::VarError::NotPresent) => String::new(),
        Err(err) => return Err(format!("failed to read M3_BUILD_COMMIT: {err}")),
    };

    let mut metadata = Vec::new();
    if channel != "stable" {
        metadata.push(channel);
    }
    if !commit.is_empty() {
        metadata.push(commit.as_str());
    }
    let long_version = if metadata.is_empty() {
        version.clone()
    } else {
        format!("{version} ({})", metadata.join(", "))
    };

    println!("cargo:rustc-env=M3_VERSION={version}");
    println!("cargo:rustc-env=M3_RELEASE_CHANNEL={channel}");
    println!("cargo:rustc-env=M3_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=M3_LONG_VERSION={long_version}");
    Ok(())
}

fn validate_semver(raw: &str) -> Result<(), String> {
    if raw.starts_with('v') || raw.starts_with('V') {
        return Err(format!("M3_BUILD_VERSION must not start with 'v': `{raw}`"));
    }
    if raw.chars().any(char::is_whitespace) {
        return Err(format!(
            "M3_BUILD_VERSION must not contain whitespace: `{raw}`"
        ));
    }

    let (core_and_pre, build_opt) = match raw.split_once('+') {
        Some((head, build)) => (head, Some(build)),
        None => (raw, None),
    };
    if let Some(build) = build_opt {
        validate_dot_segments(build, "build metadata", false, raw)?;
    }

    let (core, pre_opt) = match core_and_pre.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (core_and_pre, None),
    };

    let mut parts = core.split('.');
    let major = parts.next().unwrap_or("");
    let minor = parts.next().unwrap_or("");
    let patch = parts.next().unwrap_or("");
    validate_numeric_part(major, "major", raw)?;
    validate_numeric_part(minor, "minor", raw)?;
    validate_numeric_part(patch, "patch", raw)?;
    if parts.next().is_some() {
        return Err(format!(
            "invalid M3_BUILD_VERSION `{raw}`: expected MAJOR.MINOR.PATCH"
        ));
    }

    if let Some(pre) = pre_opt {
        validate_dot_segments(pre, "pre-release", true, raw)?;
    }
    Ok(())
}

fn validate_numeric_part(segment: &str, label: &str, full: &str) -> Result<(), String> {
    if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "invalid {label} component in M3_BUILD_VERSION `{full}`"
        ));
    }
    if segment.len() != 1 && segment.starts_with('0') {
        return Err(format!(
            "leading zero not allowed in {label} component of M3_BUILD_VERSION `{full}`"
        ));
    }
    Ok(())
}

fn validate_dot_segments(
    raw: &str,
    label: &str,
    forbid_numeric_leading_zero: bool,
    full: &str,
) -> Result<(), String> {
    if raw.is_empty() {
        return Err(format!(
            "empty {label} section in M3_BUILD_VERSION `{full}`"
        ));
    }
    for seg in raw.split('.') {
        if seg.is_empty() {
            return Err(format!(
                "empty {label} identifier in M3_BUILD_VERSION `{full}`"
            ));
        }
        if !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(format!(
                "invalid {label} identifier `{seg}` in M3_BUILD_VERSION `{full}`"
            ));
        }
        if forbid_numeric_leading_zero
            && seg.bytes().all(|b| b.is_ascii_digit())
            && seg.len() > 1
            && seg.starts_with('0')
        {
            return Err(format!(
                "leading zero not allowed in M3_BUILD_VERSION pre-release `{full}`"
            ));
        }
    }
    Ok(())
}
