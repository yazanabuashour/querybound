use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{AppError, ContractError};
use crate::load::sha256;
use crate::validate::validate_manifest_version;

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

pub fn verify_fixture(root: &Path, manifest_path: &Path) -> Result<FixtureReceipt, AppError> {
    let data = fs::read(manifest_path).map_err(|error| {
        AppError::other(format!(
            "read manifest {}: {error}",
            manifest_path.display()
        ))
    })?;
    let manifest: FixtureManifest = serde_json::from_slice(&data)
        .map_err(|error| ContractError::new("invalid_manifest", "$", error.to_string()))?;
    validate_manifest_version(&manifest.manifest_version)?;
    validate_manifest_metadata(&manifest)?;

    for file in &manifest.files {
        let relative = Path::new(&file.path);
        if relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(ContractError::new(
                "invalid_manifest",
                &file.path,
                "frozen file path must be a normalized relative path",
            )
            .into());
        }
        let path = root.join(relative);
        let content = fs::read(&path).map_err(|error| {
            AppError::other(format!("read frozen file {}: {error}", path.display()))
        })?;
        let actual_bytes = u64::try_from(content.len()).map_err(|error| {
            AppError::other(format!("measure frozen file {}: {error}", path.display()))
        })?;
        if actual_bytes != file.bytes {
            return Err(ContractError::new(
                "fixture_mismatch",
                &file.path,
                format!(
                    "resource=bytes configured={} requested={actual_bytes}",
                    file.bytes
                ),
            )
            .into());
        }
        let actual = hex_digest(&content);
        if actual != file.sha256 {
            return Err(ContractError::new(
                "fixture_mismatch",
                &file.path,
                format!(
                    "resource=sha256 configured={} requested={actual}",
                    file.sha256
                ),
            )
            .into());
        }
    }
    verify_manifest_digest(manifest_path, &data)?;
    Ok(FixtureReceipt {
        manifest: manifest.id,
        digest: sha256(&data),
        files: manifest.files.len(),
        status: "verified",
    })
}

fn validate_manifest_metadata(manifest: &FixtureManifest) -> Result<(), ContractError> {
    if manifest.id.is_empty()
        || manifest.frozen_at.is_empty()
        || manifest.files.is_empty()
        || manifest.measurements.is_empty()
        || manifest.versions.is_empty()
    {
        return Err(ContractError::new(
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
            return Err(ContractError::new(
                "invalid_manifest",
                format!("$.measurements.{name}"),
                "records must equal eligible baseline, eligible candidate, and excluded spans",
            ));
        }
        if measurement.groups == 0 {
            return Err(ContractError::new(
                "invalid_manifest",
                format!("$.measurements.{name}.groups"),
                "at least one expected group is required",
            ));
        }
    }
    Ok(())
}

fn verify_manifest_digest(manifest_path: &Path, data: &[u8]) -> Result<(), AppError> {
    let digest_path = manifest_path.with_file_name("manifest.sha256");
    let content = fs::read_to_string(&digest_path).map_err(|error| {
        AppError::other(format!(
            "read manifest digest {}: {error}",
            digest_path.display()
        ))
    })?;
    let mut fields = content.split_whitespace();
    let Some(configured) = fields.next() else {
        return Err(ContractError::new(
            "invalid_manifest",
            digest_path.display().to_string(),
            "expected '<sha256>  manifest.json'",
        )
        .into());
    };
    let name = fields.next();
    if name != Some("manifest.json") || fields.next().is_some() {
        return Err(ContractError::new(
            "invalid_manifest",
            digest_path.display().to_string(),
            "expected '<sha256>  manifest.json'",
        )
        .into());
    }
    let actual = hex_digest(data);
    if configured != actual {
        return Err(ContractError::new(
            "fixture_mismatch",
            digest_path.display().to_string(),
            format!("resource=sha256 configured={configured} requested={actual}"),
        )
        .into());
    }
    Ok(())
}

fn hex_digest(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    format!("{digest:x}")
}
