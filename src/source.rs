use crate::{
    manifest::{PERSISTENT, Variant, compare, stable},
    processors::Processor,
};
use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env, fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::LazyLock,
};

static CONTENT: LazyLock<PathBuf> = LazyLock::new(|| {
    env::var_os("VTL_CONTENT_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../content"))
});

pub fn has_content() -> Result<bool> {
    Ok(CONTENT.try_exists()?)
}

pub fn repository() -> Result<PathBuf> {
    CONTENT
        .canonicalize()
        .with_context(|| format!("content repository: {}", CONTENT.display()))
}

pub fn check_build_inputs(keys: &Path) -> Result<()> {
    let content = repository()?;
    let key_root = keys
        .try_exists()?
        .then(|| keys.canonicalize())
        .transpose()?;
    for output in [Path::new(".workspace"), Path::new("dist")] {
        if output.try_exists()? {
            let output = output.canonicalize()?;
            ensure!(
                !content.starts_with(&output) && !output.starts_with(&content),
                "content repository must be outside build directories: {}",
                CONTENT.display()
            );
            ensure!(
                !key_root
                    .as_ref()
                    .is_some_and(|root| root.starts_with(&output)),
                "key directory must be outside build directories: {}",
                keys.display()
            );
        }
    }
    Ok(())
}

pub fn git_cmd() -> Command {
    let mut cmd = Command::new("git");
    // Never discover a parent repository when the selected directory is not a Git root.
    cmd.args(["--no-optional-locks", "-C"])
        .arg(&*CONTENT)
        .arg("--git-dir=.git");
    cmd
}

pub fn git(args: &[&str], input: &[u8]) -> Result<String> {
    let mut child = git_cmd()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(input)?;
    let out = child.wait_with_output()?;
    ensure!(
        out.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?
        .trim_end_matches(['\r', '\n'])
        .to_owned())
}

pub enum Blobs {
    Worktree,
    Git {
        head: String,
        process: Child,
        stream: BufReader<ChildStdout>,
    },
}

impl Blobs {
    pub fn products() -> Result<Self> {
        let changes = git(
            &["status", "--porcelain", "-unormal", "--", "products"],
            &[],
        )?;
        ensure!(
            changes.is_empty(),
            "uncommitted changes under products/; commit or move them before building:\n{changes}"
        );
        let head = git(&["rev-parse", "--verify", "HEAD"], &[])
            .context("commit the content repository first")?;
        // Share one cat-file process across the whole committed snapshot.
        let mut process = git_cmd()
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stream = BufReader::with_capacity(128 * 1024, process.stdout.take().unwrap());
        Ok(Self::Git {
            head,
            process,
            stream,
        })
    }

    pub fn read<T>(
        &mut self,
        id: &str,
        consume: impl FnOnce(&mut dyn Read, u64) -> Result<T>,
    ) -> Result<T> {
        let Self::Git {
            process, stream, ..
        } = self
        else {
            let mut file = fs::File::open(CONTENT.join(id))?;
            let size = file.metadata()?.len();
            return consume(&mut file, size);
        };
        writeln!(process.stdin.as_mut().unwrap(), "{id}")?;
        let mut line = String::new();
        stream.read_line(&mut line)?;
        let size: u64 = line
            .trim_end()
            .strip_prefix(&format!("{id} blob "))
            .context("missing Git blob")?
            .parse()?;
        let mut reader = (&mut *stream).take(size);
        let result = consume(&mut reader, size)?;
        ensure!(reader.limit() == 0, "short Git read for {id}");
        let mut end = [0];
        stream.read_exact(&mut end)?;
        ensure!(end == *b"\n", "invalid git cat-file delimiter");
        Ok(result)
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        if let Self::Git { process, .. } = self {
            drop(process.stdin.take());
            // The child may be blocked writing a blob after a failed consumer.
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

pub fn check_product(product: &str) -> Result<()> {
    ensure!(
        !product.trim().is_empty() && !product.contains('/'),
        "invalid product directory {product:?}"
    );
    check_path(product)
}

pub fn check_package(package: &str) -> Result<()> {
    ensure!(!package.trim().is_empty(), "empty or blank package name");
    Ok(())
}

pub fn check_platform(id: &str) -> Result<()> {
    ensure!(
        id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')),
        "invalid platform identifier {id:?}"
    );
    Ok(())
}

pub fn check_path(path: &str) -> Result<()> {
    for item in path.split('/') {
        ensure!(
            !item.is_empty()
                && !item.ends_with(['.', ' '])
                && !item.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
                && !item.chars().any(char::is_control)
                && !item.eq_ignore_ascii_case(".git"),
            "unsafe path {path:?}"
        );
        let base = item.split('.').next().unwrap().to_ascii_lowercase();
        ensure!(
            !matches!(base.as_str(), "con" | "prn" | "aux" | "nul")
                && !(base.len() == 4
                    && (base.starts_with("com") || base.starts_with("lpt"))
                    && base.as_bytes()[3].is_ascii_digit()),
            "reserved path {path:?}"
        );
    }
    Ok(())
}

// Directories are implicit in a file list. A file may never mask one of them,
// including on case-insensitive filesystems.
#[derive(Default)]
pub struct Paths<'a>(HashMap<String, (&'a str, bool)>);

impl<'a> Paths<'a> {
    pub fn add(&mut self, path: &'a str) -> Result<()> {
        let mut name = path;
        loop {
            let file = name == path;
            if let Some((old, was_file)) = self.0.insert(name.to_lowercase(), (name, file)) {
                ensure!(old == name, "path case collision: {old} and {name}");
                ensure!(!file && !was_file, "path conflict: {name}");
                break;
            }
            let Some((dir, _)) = name.rsplit_once('/') else {
                break;
            };
            name = dir;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Config {
    package: String,
    platform: Option<String>,
    current: String,
    #[serde(default)]
    exclude_versions: Vec<String>,
    #[serde(default)]
    processors: Vec<Processor>,
}

type Files = BTreeMap<String, String>;

#[derive(Default)]
struct Folder {
    config: Option<String>,
    files: BTreeMap<String, Files>,
    persistent: Files,
}

pub struct Input {
    pub current: String,
    pub versions: Vec<Snapshot>,
    pub processors: Vec<Processor>,
}

pub struct Snapshot {
    pub version: String,
    pub stable: bool,
    pub files: Files,
}

impl Folder {
    fn snapshots(self, cfg: &Config, unit: &str) -> Result<Vec<Snapshot>> {
        if cfg.current == PERSISTENT {
            ensure!(
                self.files.is_empty(),
                "persistent package cannot contain versions/"
            );
            ensure!(
                !self.persistent.is_empty(),
                "missing or empty persistent/ directory"
            );
            return Ok(vec![Snapshot {
                version: PERSISTENT.into(),
                stable: true,
                files: self.persistent,
            }]);
        }
        ensure!(
            self.persistent.is_empty(),
            "persistent/ requires current = 'persistent'"
        );
        Version::parse(&cfg.current)?;
        let excluded: HashSet<_> = cfg.exclude_versions.iter().collect();
        for v in &cfg.exclude_versions {
            Version::parse(v)?;
            ensure!(self.files.contains_key(v), "unknown excluded version {v}");
        }
        ensure!(
            self.files.contains_key(&cfg.current) && !excluded.contains(&cfg.current),
            "current {} missing or excluded",
            cfg.current
        );
        let mut versions = Vec::new();
        for (v, files) in self.files {
            let version = Version::parse(&v).with_context(|| format!("invalid version {v}"))?;
            if excluded.contains(&v) {
                println!("Excluded: {unit}/{v}");
            } else {
                let stable = stable(&version);
                versions.push((
                    version,
                    Snapshot {
                        version: v,
                        stable,
                        files,
                    },
                ));
            }
        }
        versions.sort_by(|a, b| compare(&a.0, &b.0));
        Ok(versions.into_iter().map(|(_, snapshot)| snapshot).collect())
    }
}

// Tracked paths can be absent on disk. Never follow links to files outside locals/.
fn local_file<'a>(path: &'a str, dirs: &mut HashSet<&'a str>) -> Result<bool> {
    for (end, _) in path.match_indices('/') {
        let dir = &path[..end];
        if dirs.contains(dir) {
            continue;
        }
        let meta = match fs::symlink_metadata(CONTENT.join(dir)) {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        if meta.is_file() {
            return Ok(false); // A file replaced a tracked directory.
        }
        ensure!(meta.is_dir(), "unsupported local directory {dir}");
        dirs.insert(dir);
    }
    let full = CONTENT.join(path);
    match fs::symlink_metadata(&full) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(meta) if meta.is_dir() && !full.join(".git").try_exists()? => Ok(false),
        Ok(_) => bail!("unsupported local entry {path}"),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub fn snapshot(blobs: &mut Blobs) -> Result<BTreeMap<Variant, Input>> {
    let (root, tree) = match blobs {
        Blobs::Git { head, .. } => (
            "products",
            git(
                &["ls-tree", "-r", "-z", "--full-tree", head, "--", "products"],
                &[],
            )?,
        ),
        Blobs::Worktree => (
            "locals",
            git(
                &[
                    "ls-files",
                    "-z",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                    "--deduplicate",
                    "--",
                    "locals",
                ],
                &[],
            )?,
        ),
    };
    let mut folders = BTreeMap::<(&str, &str), Folder>::new();
    let mut names = Paths::default();
    let mut dirs = HashSet::new();
    for entry in tree.split_terminator('\0') {
        let (id, path) = match blobs {
            Blobs::Git { .. } => {
                let (prefix, path) = entry.split_once('\t').context("malformed Git listing")?;
                let oid = prefix
                    .strip_prefix("100644 blob ")
                    .or_else(|| prefix.strip_prefix("100755 blob "))
                    .with_context(|| format!("unsupported Git entry {path}"))?;
                (oid, path)
            }
            Blobs::Worktree => (entry, entry),
        };
        check_path(path)?;
        if matches!(blobs, Blobs::Worktree) && !local_file(path, &mut dirs)? {
            continue;
        }
        names.add(path)?;
        let mut parts = path.splitn(4, '/');
        let (Some(base), Some(product), Some(unit), Some(tail)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            bail!("unexpected content path: {path}")
        };
        ensure!(base == root, "wrong root");
        let folder = folders.entry((product, unit)).or_default();
        if tail == "package.toml" {
            folder.config = Some(id.to_owned());
        } else if let Some(file) = tail.strip_prefix("persistent/") {
            folder.persistent.insert(file.into(), id.to_owned());
        } else if let Some((v, file)) = tail
            .strip_prefix("versions/")
            .and_then(|s| s.split_once('/'))
        {
            folder
                .files
                .entry(v.into())
                .or_default()
                .insert(file.into(), id.to_owned());
        } else {
            bail!("unexpected content path: {path}")
        }
    }
    if folders.is_empty() {
        match blobs {
            Blobs::Worktree => bail!("no packages under locals/"),
            Blobs::Git { .. } => {
                bail!("no committed packages under products/; refusing an empty deployment")
            }
        }
    }
    let schema = serde_json::from_str(include_str!("../schema/package.schema.json"))?;
    let validator = jsonschema::draft202012::new(&schema)?;
    let mut inputs = BTreeMap::new();
    for ((product, unit), folder) in folders {
        check_product(product)?;
        let path = format!("{root}/{product}/{unit}/package.toml");
        let id = folder
            .config
            .as_deref()
            .with_context(|| format!("missing {path}"))?;
        let cfg: Config = blobs
            .read(id, |reader, _| {
                let mut raw = String::new();
                reader.read_to_string(&mut raw)?;
                let value: serde_json::Value = toml::from_str(&raw)?;
                if let Err(error) = validator.validate(&value) {
                    bail!("schema {}: {error}", error.instance_path());
                }
                // Decode from TOML itself so format samples keep dates and non-finite floats.
                Ok(toml::from_str(&raw)?)
            })
            .with_context(|| path.clone())?;
        check_package(&cfg.package).with_context(|| path.clone())?;
        let mut processors = HashSet::new();
        for processor in &cfg.processors {
            if let Processor::ValidateToml((_, sample)) = processor {
                ensure!(
                    sample.is_table(),
                    "{path}: validate_toml requires a format table"
                );
            }
            ensure!(
                processors.insert(processor.name()),
                "{path}: duplicate processor {}",
                processor.name()
            );
        }
        let versions = folder
            .snapshots(&cfg, &format!("{product}/{unit}"))
            .with_context(|| path.clone())?;
        let variant = Variant {
            product: product.into(),
            package: cfg.package,
            platform: cfg.platform.unwrap_or_else(|| "any".into()),
        };
        ensure!(
            inputs
                .insert(
                    variant,
                    Input {
                        current: cfg.current,
                        versions,
                        processors: cfg.processors,
                    }
                )
                .is_none(),
            "{path}: duplicate product/package/platform"
        );
    }
    Ok(inputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_names_are_single_safe_directory_names() {
        for name in ["RokuRoku", "星际 Demo#1", "🎮", "50%+"] {
            check_product(name).unwrap();
        }
        for name in [
            "", " ", "\u{3000}", ".", "..", ".git", "a/b", "a\\b", "CON", "x:",
        ] {
            assert!(check_product(name).is_err(), "{name:?}");
        }
    }
}
