use anyhow::{Result, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::cmp::Ordering;

pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha512::digest(bytes))
}

pub fn valid_hash(s: &str) -> bool {
    s.len() == 128
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn manifest_path(sha: &str) -> String {
    format!("manifests/{}/{sha}.json", &sha[..2])
}

pub fn object_path(sha: &str) -> String {
    format!("objects/{}/{sha}.bin", &sha[..2])
}

pub fn product_path(product: &str) -> String {
    format!("products/{product}/index.json")
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Variant {
    pub product: String,
    pub package: String,
    pub platform: String,
}

impl Variant {
    pub fn key(&self, version: &str) -> String {
        format!(
            "{}/{}/{}/{}",
            self.product, self.package, self.platform, version
        )
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub sha512: String,
    pub size: u64,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Content {
    pub size: u64,
    pub sha512: String,
    pub chunks: Vec<Chunk>,
}

#[derive(Serialize, Deserialize)]
pub struct File {
    pub path: String,
    #[serde(flatten)]
    pub data: Content,
}

#[derive(Serialize, Deserialize)]
pub struct Manifest {
    pub schema_version: u8,
    #[serde(flatten)]
    pub variant: Variant,
    pub version: String,
    pub files: Vec<File>,
}

#[derive(Serialize, Deserialize)]
pub struct Index {
    pub schema_version: u8,
    pub product: String,
    pub packages: Vec<Package>,
}

#[derive(Serialize, Deserialize)]
pub struct Package {
    pub package: String,
    pub platform: String,
    pub current: String,
    pub versions: Versions,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Versions {
    pub stable: Vec<Release>,
    pub unstable: Vec<Release>,
}

#[derive(Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub manifest_sha512: String,
}

fn stable(v: &Version) -> bool {
    v.pre.is_empty() && v.build.is_empty()
}

// Metadata does not affect SemVer precedence. Break ties by the complete spelling.
pub fn compare(a: &Version, b: &Version) -> Ordering {
    b.cmp_precedence(a)
        .then_with(|| a.build.as_str().cmp(b.build.as_str()))
}

impl Versions {
    pub fn push(&mut self, v: &Version, sha: String) {
        let group = if stable(v) {
            &mut self.stable
        } else {
            &mut self.unstable
        };
        group.push(Release {
            version: v.to_string(),
            manifest_sha512: sha,
        });
    }

    pub fn iter(&self) -> impl Iterator<Item = &Release> {
        self.stable.iter().chain(&self.unstable)
    }

    pub fn validate(&self, current: &str) -> Result<()> {
        ensure!(
            self.iter().any(|r| r.version == current),
            "current {current} is not published"
        );
        for (list, expected) in [(&self.stable, true), (&self.unstable, false)] {
            let mut prev = None;
            for r in list {
                let v = Version::parse(&r.version)?;
                ensure!(stable(&v) == expected, "incorrect version group: {v}");
                if let Some(last) = prev {
                    ensure!(
                        compare(&last, &v).is_lt(),
                        "duplicate or unsorted version: {v}"
                    );
                }
                prev = Some(v);
            }
        }
        Ok(())
    }
}
