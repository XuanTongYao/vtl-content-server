use crate::{
    manifest::{Manifest, PERSISTENT, valid_hash},
    signing::Jws,
    source::{check_product, git, git_cmd},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader},
    process::Stdio,
};

const RELEASES: &str = "refs/tags/vtl/releases";
const PENDING: &str = "refs/vtl/pending";

#[derive(Default)]
pub struct Ledger {
    count: usize,
    tip: Option<String>,
    hashes: BTreeMap<String, String>,
    pub indexes: BTreeMap<String, Jws>,
    pub objects: BTreeSet<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Delta {
    previous: Option<String>,
    hashes: BTreeMap<String, String>,
    pub indexes: BTreeMap<String, Option<Jws>>,
    pub added: BTreeSet<String>,
    pub removed: BTreeSet<String>,
}

struct Tag {
    id: String,
    number: usize,
    delta: Delta,
}

// Read all compact JSON messages in numeric order with one Git process.
fn tags(prefix: &str, mut visit: impl FnMut(Tag) -> Result<()>) -> Result<()> {
    let mut child = git_cmd()
        .args([
            "for-each-ref",
            "--sort=version:refname",
            "--format=%(refname)%00%(objectname)%00%(tag)%00%(type)%00%(contents)",
            prefix,
        ])
        .stdout(Stdio::piped())
        .spawn()?;
    let reader = BufReader::new(child.stdout.take().unwrap());
    let result = reader.lines().try_for_each(|line| -> Result<()> {
        let line = line?;
        let mut parts = line.splitn(5, '\0');
        let [
            Some(name),
            Some(id),
            Some(tag),
            Some("commit"),
            Some(message),
        ] = std::array::from_fn(|_| parts.next())
        else {
            anyhow::bail!("invalid release record under {prefix}");
        };
        let number: usize = tag
            .strip_prefix("vtl/releases/")
            .context("unexpected release tag")?
            .parse()?;
        ensure!(
            number > 0
                && tag == format!("vtl/releases/{number}")
                && (name == PENDING || name == format!("refs/tags/{tag}")),
            "unexpected release ref: {name}"
        );
        visit(Tag {
            id: id.into(),
            number,
            delta: serde_json::from_str(message)
                .with_context(|| format!("invalid release record: {name}"))?,
        })
    });
    let status = child.wait()?;
    result?;
    ensure!(status.success(), "cannot read release history: {status}");
    Ok(())
}

fn pending() -> Result<Tag> {
    let mut result = None;
    tags(PENDING, |tag| {
        result = Some(tag);
        Ok(())
    })?;
    result.context("no pending deployment")
}

impl Ledger {
    fn load() -> Result<Self> {
        let mut state = Ledger::default();
        tags(RELEASES, |tag| {
            state.check_next(&tag)?;
            for (key, hash) in tag.delta.hashes {
                ensure!(
                    valid_hash(&hash) && state.hashes.insert(key, hash).is_none(),
                    "invalid or duplicate version hash"
                );
            }
            state.update_indexes(tag.delta.indexes)?;
            for hash in tag.delta.removed {
                ensure!(state.objects.remove(&hash), "unknown removed chunk");
            }
            for hash in tag.delta.added {
                ensure!(
                    valid_hash(&hash) && state.objects.insert(hash),
                    "invalid or duplicate chunk"
                );
            }
            state.tip = Some(tag.id);
            state.count += 1;
            Ok(())
        })?;
        Ok(state)
    }

    fn check_next(&self, tag: &Tag) -> Result<()> {
        ensure!(
            tag.number == self.count + 1 && tag.delta.previous == self.tip,
            "missing or conflicting release history at vtl/releases/{}",
            self.count + 1
        );
        Ok(())
    }

    fn update_indexes(&mut self, indexes: BTreeMap<String, Option<Jws>>) -> Result<()> {
        for (name, index) in indexes {
            check_product(&name)?;
            if let Some(index) = index {
                self.indexes.insert(name, index);
            } else {
                ensure!(
                    self.indexes.remove(&name).is_some(),
                    "unknown removed product: {name}"
                );
            }
        }
        Ok(())
    }

    pub fn for_build() -> Result<Self> {
        ensure!(
            git(&["for-each-ref", "--format=%(refname)", PENDING], &[])?.is_empty(),
            "pending deployment: run npm run recover"
        );
        Self::load()
    }

    pub fn record(&self, delta: &mut Delta, manifest: &Manifest, hash: &str) -> Result<()> {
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
            delta.hashes.insert(key, hash.into());
        }
        Ok(())
    }

    fn verify_tip(&self) -> String {
        match &self.tip {
            Some(id) => format!("verify {RELEASES}/{} {id}\n", self.count),
            None => String::new(),
        }
    }

    pub fn prepare(&self, source: &str, mut delta: Delta) -> Result<()> {
        let number = self.count + 1;
        delta.previous.clone_from(&self.tip);
        let tagger = git(&["var", "GIT_COMMITTER_IDENT"], &[])?;
        let mut raw =
            format!("object {source}\ntype commit\ntag vtl/releases/{number}\ntagger {tagger}\n\n")
                .into_bytes();
        serde_json::to_writer(&mut raw, &delta)?;
        let id = git(&["mktag"], &raw)?;
        git(
            &["update-ref", "--stdin"],
            format!(
                "{}verify {RELEASES}/{number}\ncreate {PENDING} {id}\n",
                self.verify_tip()
            )
            .as_bytes(),
        )?;
        println!("Pending deployment: {id}");
        Ok(())
    }
}

pub fn candidate() -> Result<()> {
    let tag = pending()?;
    let mut state = Ledger::load()?;
    state.check_next(&tag)?;
    state.update_indexes(tag.delta.indexes)?;
    #[derive(Serialize)]
    struct Candidate {
        id: String,
        indexes: BTreeMap<String, Jws>,
        hashes: BTreeMap<String, String>,
        added: BTreeSet<String>,
    }
    serde_json::to_writer(
        std::io::stdout().lock(),
        &Candidate {
            id: tag.id,
            indexes: state.indexes,
            hashes: tag.delta.hashes,
            added: tag.delta.added,
        },
    )?;
    Ok(())
}

pub fn resolve(id: &str, accept: bool) -> Result<()> {
    let tag = pending()?;
    ensure!(tag.id == id, "pending deployment changed");
    let mut commands = format!("delete {PENDING} {id}\n");
    if accept {
        let state = Ledger::load()?;
        state.check_next(&tag)?;
        commands.push_str(&state.verify_tip());
        commands.push_str(&format!("create {RELEASES}/{} {id}\n", tag.number));
    }
    git(&["update-ref", "--stdin"], commands.as_bytes())?;
    Ok(())
}
