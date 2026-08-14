mod contracts;
mod explain;

use std::error::Error;
use std::path::{Path, PathBuf};

use crate::error::QueryboundError;
use crate::load::{load_catalog, load_policy, load_profile, load_request};
use crate::model::{BackendProfile, Catalog, Loaded, Policy, Request};

type TestResult = Result<(), Box<dyn Error>>;
type BuildInputs = (
    Loaded<Request>,
    Loaded<Catalog>,
    Loaded<BackendProfile>,
    Loaded<Policy>,
);

fn load_build_inputs(profile_name: &str) -> Result<BuildInputs, QueryboundError> {
    let root = repo_root();
    Ok((
        load_request(&root.join("examples/request.json"))?,
        load_catalog(&root.join("catalog/v0/catalog.json"))?,
        load_profile(&root.join("profiles/v0").join(profile_name))?,
        load_policy(&root.join("policies/development-tenant-a.json"))?,
    ))
}

fn load_v1_build_inputs(profile_name: &str) -> Result<BuildInputs, QueryboundError> {
    let root = repo_root();
    Ok((
        load_request(&root.join("examples/request-v1.json"))?,
        load_catalog(&root.join("catalog/v1/catalog.json"))?,
        load_profile(&root.join("profiles/v1").join(profile_name))?,
        load_policy(&root.join("policies/development-tenant-a.json"))?,
    ))
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}
