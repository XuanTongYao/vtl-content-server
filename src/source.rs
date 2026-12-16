use crate::manifest::{Variant, compare};
use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdout, Command, Stdio},
};

pub fn git_cmd() -> Command {
    let mut cmd = Command::new("git");
    cmd.args(["--no-optional-locks", "-C", "../content"]);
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

// One batch process for all blobs. Bound every consumer to this object's size.
pub struct Blobs {
    process: Child,
    stream: BufReader<ChildStdout>,
}

impl Blobs {
    pub fn open() -> Result<Self> {
        let mut process = git_cmd()
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stream = BufReader::with_capacity(128 * 1024, process.stdout.take().unwrap());
        Ok(Self { process, stream })
    }

    pub fn read<T>(
        &mut self,
        oid: &str,
        consume: impl FnOnce(&mut dyn Read, u64) -> Result<T>,
    ) -> Result<T> {
        writeln!(self.process.stdin.as_mut().unwrap(), "{oid}")?;
        let mut line = String::new();
        self.stream.read_line(&mut line)?;
        let size: u64 = line
            .trim_end()
            .strip_prefix(&format!("{oid} blob "))
            .context("missing Git blob")?
            .parse()?;
        let mut reader = (&mut self.stream).take(size);
        let result = consume(&mut reader, size)?;
        ensure!(reader.limit() == 0, "short Git read for {oid}");
        let mut end = [0];
        self.stream.read_exact(&mut end)?;
        ensure!(end == *b"\n", "invalid git cat-file delimiter");
        Ok(result)
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        // The child may be blocked writing a blob after a failed consumer.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

pub fn check_id(id: &str) -> Result<()> {
    ensure!(
        id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')),
        "invalid identifier {id:?}"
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

#[derive(Deserialize)]
struct Config {
    package: String,
    platform: Option<String>,
    current: String,
    #[serde(default)]
    exclude_versions: Vec<String>,
}

#[derive(Default)]
struct Folder {
    config: Option<String>,
    files: BTreeMap<String, BTreeMap<String, String>>,
}

pub struct Input {
    pub current: String,
    pub versions: Vec<(Version, BTreeMap<String, String>)>,
}

pub fn snapshot(root: &str, blobs: &mut Blobs) -> Result<(String, BTreeMap<Variant, Input>)> {
    let head = git(&["rev-parse", "--verify", "HEAD"], &[])
        .context("commit the content repository first")?;
    if !git(&["status", "--porcelain", "--untracked-files=normal"], &[])?.is_empty() {
        eprintln!("Warning: ignoring uncommitted content. Building HEAD {head}");
    }
    let tree = git(
        &["ls-tree", "-r", "-z", "--full-tree", &head, "--", root],
        &[],
    )?;
    let mut folders = BTreeMap::<(&str, &str), Folder>::new();
    let mut names = BTreeMap::new();
    for entry in tree.split_terminator('\0') {
        let (prefix, path) = entry.split_once('\t').context("malformed Git listing")?;
        ensure!(
            prefix.starts_with("100644 blob ") || prefix.starts_with("100755 blob "),
            "unsupported Git entry {path}"
        );
        check_path(path)?;
        let mut name = path;
        loop {
            match names.insert(name.to_lowercase(), name) {
                Some(old) => {
                    ensure!(old == name, "path case collision: {old} and {name}");
                    break;
                }
                None => {
                    if let Some((dir, _)) = name.rsplit_once('/') {
                        name = dir
                    } else {
                        break;
                    }
                }
            }
        }
        let oid = prefix.split_whitespace().last().unwrap().to_owned();
        let mut parts = path.splitn(4, '/');
        let (Some(base), Some(product), Some(unit), Some(tail)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            bail!("unexpected content path: {path}")
        };
        ensure!(base == root, "wrong root");
        check_id(product)?;
        let folder = folders.entry((product, unit)).or_default();
        if tail == "package.toml" {
            folder.config = Some(oid);
        } else if let Some((v, file)) = tail
            .strip_prefix("versions/")
            .and_then(|s| s.split_once('/'))
        {
            folder
                .files
                .entry(v.into())
                .or_default()
                .insert(file.into(), oid);
        } else {
            bail!("unexpected content path: {path}")
        }
    }
    ensure!(
        !folders.is_empty(),
        "no committed packages under {root}/; refusing an empty deployment"
    );
    let schema = serde_json::from_str(include_str!("../schema/package.schema.json"))?;
    let validator = jsonschema::draft202012::new(&schema)?;
    let mut inputs = BTreeMap::new();
    for ((product, unit), folder) in folders {
        let path = format!("{root}/{product}/{unit}/package.toml");
        let oid = folder.config.with_context(|| format!("missing {path}"))?;
        let cfg: Config = blobs
            .read(&oid, |reader, _| {
                let mut raw = String::new();
                reader.read_to_string(&mut raw)?;
                let value: serde_json::Value = toml::from_str(&raw)?;
                if let Err(error) = validator.validate(&value) {
                    bail!("schema {}: {error}", error.instance_path());
                }
                Ok(serde_json::from_value(value)?)
            })
            .with_context(|| path.clone())?;
        Version::parse(&cfg.current).with_context(|| path.clone())?;
        let excluded: HashSet<_> = cfg.exclude_versions.iter().collect();
        for v in &cfg.exclude_versions {
            Version::parse(v).with_context(|| path.clone())?;
            ensure!(
                folder.files.contains_key(v),
                "{path}: unknown excluded version {v}"
            );
        }
        ensure!(
            folder.files.contains_key(&cfg.current) && !excluded.contains(&cfg.current),
            "{path}: current {} missing or excluded",
            cfg.current
        );
        let mut versions = Vec::new();
        for (v, files) in folder.files {
            let version =
                Version::parse(&v).with_context(|| format!("{path}: invalid version {v}"))?;
            if !excluded.contains(&v) {
                versions.push((version, files));
            } else {
                println!("Excluded: {product}/{unit}/{v}");
            }
        }
        versions.sort_by(|a, b| compare(&a.0, &b.0));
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
                        versions
                    }
                )
                .is_none(),
            "{path}: duplicate product/package/platform"
        );
    }
    Ok((head, inputs))
}
