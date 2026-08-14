#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::path::Path;

use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::error::{ContractError, QueryboundError};
use crate::model::{BackendProfile, Catalog, Loaded, Policy, Request};
use crate::validate::{validate_catalog, validate_policy, validate_profile};

#[cfg(test)]
pub fn load_request(path: &Path) -> Result<Loaded<Request>, QueryboundError> {
    load_json(path, "request")
}

pub fn load_request_bytes(data: &[u8], source: &str) -> Result<Loaded<Request>, QueryboundError> {
    load_json_bytes(data, "request", source)
}

#[cfg(test)]
pub fn load_catalog(path: &Path) -> Result<Loaded<Catalog>, QueryboundError> {
    let loaded = load_json(path, "catalog")?;
    validate_catalog(&loaded.value)?;
    Ok(loaded)
}

pub fn load_catalog_bytes(data: &[u8], source: &str) -> Result<Loaded<Catalog>, QueryboundError> {
    let loaded = load_json_bytes(data, "catalog", source)?;
    validate_catalog(&loaded.value)?;
    Ok(loaded)
}

#[cfg(test)]
pub fn load_profile(path: &Path) -> Result<Loaded<BackendProfile>, QueryboundError> {
    let loaded = load_json(path, "backend profile")?;
    validate_profile(&loaded.value)?;
    Ok(loaded)
}

pub fn load_profile_bytes(
    data: &[u8],
    source: &str,
) -> Result<Loaded<BackendProfile>, QueryboundError> {
    let loaded = load_json_bytes(data, "backend profile", source)?;
    validate_profile(&loaded.value)?;
    Ok(loaded)
}

#[cfg(test)]
pub fn load_policy(path: &Path) -> Result<Loaded<Policy>, QueryboundError> {
    let loaded = load_json(path, "policy")?;
    validate_policy(&loaded.value)?;
    Ok(loaded)
}

pub fn load_policy_bytes(data: &[u8], source: &str) -> Result<Loaded<Policy>, QueryboundError> {
    let loaded = load_json_bytes(data, "policy", source)?;
    validate_policy(&loaded.value)?;
    Ok(loaded)
}

#[cfg(test)]
fn load_json<T: DeserializeOwned>(path: &Path, kind: &str) -> Result<Loaded<T>, QueryboundError> {
    let data = fs::read(path).map_err(|error| {
        QueryboundError::other(format!("read {kind} {}: {error}", path.display()))
    })?;
    load_json_bytes(&data, kind, &path.display().to_string())
}

fn load_json_bytes<T: DeserializeOwned>(
    data: &[u8],
    kind: &str,
    source: &str,
) -> Result<Loaded<T>, QueryboundError> {
    let value = serde_json::from_slice(data).map_err(|error| {
        ContractError::new("invalid_json", "$", format!("{kind} {source}: {error}"))
    })?;
    let digest = canonical_digest(data)
        .map_err(|error| QueryboundError::other(format!("digest {kind} {source}: {error}")))?;
    Ok(Loaded { value, digest })
}

fn canonical_digest(data: &[u8]) -> Result<String, serde_json::Error> {
    let value: serde_json::Value = serde_json::from_slice(data)?;
    let canonical = serde_json::to_vec(&value)?;
    Ok(sha256(&escape_html(&canonical)))
}

// Preserve the canonical digest encoding established by the first build.
fn escape_html(json: &[u8]) -> Vec<u8> {
    let mut escaped = Vec::with_capacity(json.len());
    let mut index = 0;
    while let Some((byte, tail)) = json.get(index).copied().zip(json.get(index..)) {
        let replacement = match tail.get(..3) {
            Some([0xe2, 0x80, 0xa8]) => Some((b"\\u2028".as_slice(), 3)),
            Some([0xe2, 0x80, 0xa9]) => Some((b"\\u2029".as_slice(), 3)),
            _ => match byte {
                b'<' => Some((b"\\u003c".as_slice(), 1)),
                b'>' => Some((b"\\u003e".as_slice(), 1)),
                b'&' => Some((b"\\u0026".as_slice(), 1)),
                _ => None,
            },
        };
        if let Some((replacement, consumed)) = replacement {
            escaped.extend_from_slice(replacement);
            index = index.saturating_add(consumed);
        } else {
            escaped.push(byte);
            index = index.saturating_add(1);
        }
    }
    escaped
}

pub fn sha256(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    format!("sha256:{digest:x}")
}

#[cfg(test)]
mod tests {
    use super::canonical_digest;

    #[test]
    fn canonical_digest_uses_stable_html_escaping() -> Result<(), serde_json::Error> {
        assert_eq!(
            canonical_digest(br#"{"comparison":"n > 0 & n < 2"}"#)?,
            super::sha256(br#"{"comparison":"n \u003e 0 \u0026 n \u003c 2"}"#)
        );
        Ok(())
    }
}
