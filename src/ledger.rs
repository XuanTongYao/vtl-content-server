use crate::{
    manifest::{Manifest, PERSISTENT},
    signing::Jws,
    source::git,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const RELEASES: &str = "refs/vtl/releases";
pub const PENDING: &str = "refs/vtl/pending";

#[derive(Default, Serialize, Deserialize)]
pub struct Ledger {
    pub source: String,
    pub previous: Option<String>,
    pub hashes: BTreeMap<String, String>,
    pub indexes: BTreeMap<String, Jws>,
    pub objects: BTreeSet<String>,
}

pub fn reference(name: &str) -> Result<Option<String>> {
    let id = git(&["for-each-ref", "--format=%(objectname)", name], &[])?;
    ensure!(id.bytes().all(|b| b.is_ascii_hexdigit()), "invalid {name}");
    Ok((!id.is_empty()).then_some(id))
}

pub fn load(id: &str) -> Result<Ledger> {
    Ok(serde_json::from_str(&git(
        &["show", &format!("{id}:releases.json")],
        &[],
    )?)?)
}

impl Ledger {
    pub fn record(&mut self, manifest: &Manifest, hash: &str) -> Result<()> {
        // Only immutable SemVer identities belong in the historical hash map.
        if manifest.version == PERSISTENT {
            return Ok(());
        }
        let key = manifest.variant.key(&manifest.version);
        if let Some(old) = self.hashes.get(&key) {
            ensure!(
                old == hash,
                "immutable published version changed: {key}. Create a new SemVer directory."
            );
        } else {
            println!("New version: {key}");
            self.hashes.insert(key, hash.into());
        }
        Ok(())
    }

    // Store the candidate without touching the content branch, its index or its working tree.
    pub fn prepare(&self) -> Result<()> {
        let blob = git(
            &["hash-object", "-w", "--stdin"],
            &serde_json::to_vec(self)?,
        )?;
        let tree = git(
            &["mktree"],
            format!("100644 blob {blob}\treleases.json\n").as_bytes(),
        )?;
        let mut args = vec!["commit-tree", &tree, "-p", &self.source];
        if let Some(id) = &self.previous {
            args.extend(["-p", id]);
        }
        let id = git(&args, b"VTL release snapshot\n")?;
        let prev = self.previous.as_deref().unwrap_or("");
        git(
            &["update-ref", "--stdin"],
            format!("verify {RELEASES} {prev}\ncreate {PENDING} {id}\n").as_bytes(),
        )?;
        println!("Pending deployment: {id}");
        Ok(())
    }
}

pub fn resolve(id: &str, accept: bool) -> Result<()> {
    let current = reference(PENDING)?.context("no pending deployment")?;
    ensure!(id == current, "pending deployment changed");
    let record = load(id)?;
    let mut commands = format!("delete {PENDING} {id}\n");
    if accept {
        if let Some(parent) = record.previous {
            commands.push_str(&format!("update {RELEASES} {id} {parent}\n"));
        } else {
            commands.push_str(&format!("create {RELEASES} {id}\n"));
        }
    }
    git(&["update-ref", "--stdin"], commands.as_bytes())?;
    Ok(())
}
