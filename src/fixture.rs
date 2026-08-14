use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::CliError;

const MANIFEST_VERSION: &str = "querybound-fixture-manifest/v0";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FixtureManifest {
    manifest_version: String,
    id: String,
    frozen_at: String,
    files: Vec<ManifestFile>,
    measurements: BTreeMap<String, Measurement>,
    versions: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    path: String,
    sha256: String,
    bytes: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Measurement {
    records: u64,
    eligible_baseline_spans: u64,
    eligible_candidate_spans: u64,
    excluded_spans: u64,
    groups: u64,
}

#[derive(Debug, Serialize)]
pub struct FixtureReceipt {
    manifest: String,
    digest: String,
    files: usize,
    status: &'static str,
}

pub fn verify_fixture(root: &Path, manifest_path: &Path) -> Result<FixtureReceipt, CliError> {
    let data = fs::read(manifest_path).map_err(|error| {
        CliError::internal(format!(
            "read manifest {}: {error}",
            manifest_path.display()
        ))
    })?;
    let manifest: FixtureManifest = serde_json::from_slice(&data)
        .map_err(|error| CliError::contract("invalid_manifest", "$", error.to_string()))?;
    validate_manifest(&manifest)?;

    for file in &manifest.files {
        let relative = Path::new(&file.path);
        if relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(CliError::contract(
                "invalid_manifest",
                &file.path,
                "frozen file path must be a normalized relative path",
            ));
        }
        reject_symlinks(root, relative, &file.path)?;
        let path = root.join(relative);
        let content = fs::read(&path).map_err(|error| {
            CliError::internal(format!("read frozen file {}: {error}", path.display()))
        })?;
        let actual_bytes = u64::try_from(content.len()).map_err(|error| {
            CliError::internal(format!("measure frozen file {}: {error}", path.display()))
        })?;
        if actual_bytes != file.bytes {
            return Err(CliError::contract(
                "fixture_mismatch",
                &file.path,
                format!(
                    "resource=bytes configured={} requested={actual_bytes}",
                    file.bytes
                ),
            ));
        }
        let actual = hex_digest(&content);
        if actual != file.sha256 {
            return Err(CliError::contract(
                "fixture_mismatch",
                &file.path,
                format!(
                    "resource=sha256 configured={} requested={actual}",
                    file.sha256
                ),
            ));
        }
    }
    verify_manifest_digest(manifest_path, &data)?;
    Ok(FixtureReceipt {
        manifest: manifest.id,
        digest: format!("sha256:{}", hex_digest(&data)),
        files: manifest.files.len(),
        status: "verified",
    })
}

fn validate_manifest(manifest: &FixtureManifest) -> Result<(), CliError> {
    if manifest.manifest_version != MANIFEST_VERSION {
        return Err(CliError::contract(
            "invalid_manifest",
            "$.manifest_version",
            format!("unsupported version {:?}", manifest.manifest_version),
        ));
    }
    if manifest.id.is_empty()
        || manifest.frozen_at.is_empty()
        || manifest.files.is_empty()
        || manifest.measurements.is_empty()
        || manifest.versions.is_empty()
    {
        return Err(CliError::contract(
            "invalid_manifest",
            "$",
            "manifest identity, files, measurements, and versions are required",
        ));
    }
    for (name, measurement) in &manifest.measurements {
        let accounted_records = u128::from(measurement.eligible_baseline_spans)
            .saturating_add(u128::from(measurement.eligible_candidate_spans))
            .saturating_add(u128::from(measurement.excluded_spans));
        if u128::from(measurement.records) != accounted_records {
            return Err(CliError::contract(
                "invalid_manifest",
                format!("$.measurements.{name}"),
                "records must equal eligible baseline, eligible candidate, and excluded spans",
            ));
        }
        if measurement.groups == 0 {
            return Err(CliError::contract(
                "invalid_manifest",
                format!("$.measurements.{name}.groups"),
                "at least one expected group is required",
            ));
        }
    }
    Ok(())
}

fn reject_symlinks(root: &Path, relative: &Path, manifest_path: &str) -> Result<(), CliError> {
    let mut path = root.to_path_buf();
    for component in relative.components() {
        path.push(component);
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            CliError::internal(format!("inspect frozen file {}: {error}", path.display()))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(CliError::contract(
                "invalid_manifest",
                manifest_path,
                "frozen file path must not contain symlinks",
            ));
        }
    }
    Ok(())
}

fn verify_manifest_digest(manifest_path: &Path, data: &[u8]) -> Result<(), CliError> {
    let digest_path = manifest_path.with_file_name("manifest.sha256");
    let content = fs::read_to_string(&digest_path).map_err(|error| {
        CliError::internal(format!(
            "read manifest digest {}: {error}",
            digest_path.display()
        ))
    })?;
    let mut fields = content.split_whitespace();
    let Some(configured) = fields.next() else {
        return Err(CliError::contract(
            "invalid_manifest",
            digest_path.display().to_string(),
            "expected '<sha256>  manifest.json'",
        ));
    };
    let name = fields.next();
    if name != Some("manifest.json") || fields.next().is_some() {
        return Err(CliError::contract(
            "invalid_manifest",
            digest_path.display().to_string(),
            "expected '<sha256>  manifest.json'",
        ));
    }
    let actual = hex_digest(data);
    if configured != actual {
        return Err(CliError::contract(
            "fixture_mismatch",
            digest_path.display().to_string(),
            format!("resource=sha256 configured={configured} requested={actual}"),
        ));
    }
    Ok(())
}

fn hex_digest(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    format!("{digest:x}")
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::panic_in_result_fn,
        reason = "fixture tests return Result for setup while assertions report boundary failures"
    )]

    use std::fs;

    use tempfile::tempdir;

    use super::verify_fixture;

    #[test]
    fn manifest_rejects_parent_paths() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempdir()?;
        let manifest_path = directory.path().join("manifest.json");
        fs::write(&manifest_path, manifest("../outside")?)?;

        let error = verify_fixture(directory.path(), &manifest_path)
            .err()
            .ok_or_else(|| std::io::Error::other("fixture paths must stay under the root"))?;
        assert_eq!(error.code, "invalid_manifest");
        assert_eq!(error.path.as_deref(), Some("../outside"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn manifest_rejects_symlinks() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let directory = tempdir()?;
        let outside = tempdir()?;
        fs::write(outside.path().join("outside"), "private")?;
        symlink(
            outside.path().join("outside"),
            directory.path().join("linked"),
        )?;
        let manifest_path = directory.path().join("manifest.json");
        fs::write(&manifest_path, manifest("linked")?)?;

        let error = verify_fixture(directory.path(), &manifest_path)
            .err()
            .ok_or_else(|| std::io::Error::other("fixture paths must reject symlinks"))?;
        assert_eq!(error.code, "invalid_manifest");
        assert_eq!(error.path.as_deref(), Some("linked"));
        Ok(())
    }

    fn manifest(path: &str) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec_pretty(&serde_json::json!({
            "manifest_version": "querybound-fixture-manifest/v0",
            "id": "path-test/v0",
            "frozen_at": "2026-07-30",
            "files": [{
                "path": path,
                "sha256": "unused",
                "bytes": 0
            }],
            "measurements": {
                "test": {
                    "records": 1,
                    "eligible_baseline_spans": 1,
                    "eligible_candidate_spans": 0,
                    "excluded_spans": 0,
                    "groups": 1
                }
            },
            "versions": {"fixture": "test"}
        }))
    }
}
