use crate::{
    chunk::Cache,
    ledger::{self, Delta, Ledger},
    manifest::*,
    processors,
    signing::{Jws, ProductKey},
    source::{self, Blobs},
    verify,
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

fn key_dir() -> PathBuf {
    env::var_os("VTL_KEYS_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../keys"))
}

pub fn run() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let op = args.first().map(String::as_str).unwrap_or("help");
    let work = Path::new(".workspace");
    if source::has_content()? {
        let content = source::repository()?;
        ensure!(
            !env::current_dir()?.canonicalize()?.starts_with(&content),
            "code must be outside the content repository"
        );
        for output in [work, &work.join("objects")] {
            if output.try_exists()? {
                let path = output.canonicalize()?;
                ensure!(
                    !path.starts_with(&content) && !content.starts_with(&path),
                    "content repository must be outside build directories"
                );
            }
        }
    }
    fs::create_dir_all(work)?;
    let lock = fs::File::create(work.join("build.lock"))?;
    lock.try_lock()
        .context("another local operation is running")?;
    match op {
        "build" | "prepare" | "locals" => build(op, &key_dir()),
        "gc" => Cache::load(work)?.gc(),
        "verify" => verify::site(Path::new("dist"), &key_dir()),
        "candidate" => ledger::candidate(),
        "confirm" | "discard" => ledger::resolve(
            args.get(1).context("candidate id required")?,
            op == "confirm",
        ),
        _ => bail!(
            "usage: vtl-content locals | build | verify | gc (use npm run deploy/recover for publication workflows)"
        ),
    }
}

fn write_asset(root: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, bytes)?;
    Ok(())
}

fn hash_base64(hex: &str) -> Result<String> {
    Ok(STANDARD.encode(base16ct::lower::decode(hex, &mut [0; 64])?))
}

fn build(op: &str, keys: &Path) -> Result<()> {
    source::check_build_inputs(keys)?;
    let locals = op == "locals";
    let (work, dist) = if locals {
        (
            Path::new(".workspace/locals"),
            Path::new(".workspace/locals/dist"),
        )
    } else {
        (Path::new(".workspace"), Path::new("dist"))
    };
    let mut ledger = if locals {
        Ledger::default()
    } else {
        Ledger::for_build()?
    };
    let mut delta = Delta::default();
    let mut blobs = if locals {
        Blobs::Worktree
    } else {
        Blobs::products()?
    };
    match &blobs {
        Blobs::Worktree => println!("Building locals from the working tree"),
        Blobs::Git { head, .. } => {
            println!("Building products at {head}");
        }
    }
    let inputs = source::snapshot(&mut blobs)?;
    let stage = work.join("staging");
    let backup = work.join("previous");
    // Finish an interrupted directory swap before starting a new one.
    if backup.exists() && !dist.exists() {
        fs::rename(&backup, dist)?;
    }
    if stage.exists() {
        fs::remove_dir_all(&stage)?;
    }
    fs::create_dir_all(&stage)?;
    write_asset(&stage, "_headers", verify::HEADERS)?;
    let mut cache = if locals {
        Cache::new(work)
    } else {
        Cache::load(work)?
    };
    let mut products = BTreeMap::<String, Vec<Package>>::new();
    let mut processors = processors::Session::new(keys);
    for (variant, input) in inputs {
        let mut versions = Versions::default();
        for snapshot in input.versions {
            let mut files = Vec::with_capacity(snapshot.files.len());
            for (path, id) in snapshot.files {
                let data = cache
                    .materialize(&id, &mut blobs)
                    .with_context(|| format!("{}: {path}", variant.key(&snapshot.version)))?;
                files.push(File { path, data });
            }
            if !input.processors.is_empty() {
                files = processors
                    .run(files, &input.processors, &mut cache, &variant.product)
                    .with_context(|| variant.key(&snapshot.version))?;
            }
            for file in &mut files {
                cache.link_chunks(&file.data, &stage).with_context(|| {
                    format!("{}: {}", variant.key(&snapshot.version), file.path)
                })?;
                file.data.sha512 = hash_base64(&file.data.sha512)?;
                for chunk in &mut file.data.chunks {
                    chunk.sha512 = hash_base64(&chunk.sha512)?;
                }
            }
            let value = Manifest {
                schema_version: 1,
                variant: variant.clone(),
                version: snapshot.version,
                files,
            };
            let raw = serde_json::to_vec(&value)?;
            let digest = hash(&raw);
            ledger.record(&mut delta, &value, &digest)?;
            write_asset(&stage, &manifest_path(&digest), &raw)?;
            versions.push(
                Release {
                    version: value.version,
                    manifest_sha512: hash_base64(&digest)?,
                },
                snapshot.stable,
            );
        }
        products.entry(variant.product).or_default().push(Package {
            package: variant.package,
            platform: variant.platform,
            current: input.current,
            versions,
        });
    }
    for (product, packages) in products {
        let dir = keys.join(&product);
        let key = ProductKey::load(&dir)?;
        if locals {
            let private = dir.join("private.pem");
            ensure!(
                private.is_file(),
                "Missing local signing key: {}",
                private.display()
            );
            println!("Verification key: {}", dir.join("public.pem").display());
        }
        let index = Index {
            schema_version: 1,
            product: product.clone(),
            packages,
        };
        let path = product_path(&product);
        let bytes = serde_json::to_vec(&index)?;
        let cached = fs::read(dist.join(&path))
            .ok()
            .and_then(|b| serde_json::from_slice::<Jws>(&b).ok());
        let last = ledger.indexes.remove(&product);
        let jws = key.sign(&dir, &bytes, last.iter().chain(cached.as_ref()))?;
        write_asset(&stage, &path, &serde_json::to_vec(&jws)?)?;
        if last.as_ref() != Some(&jws) {
            println!("Changed product: {product}");
            delta.indexes.insert(product, Some(jws));
        }
    }
    for removed in std::mem::take(&mut ledger.indexes).into_keys() {
        println!("Removed product: {removed}");
        delta.indexes.insert(removed, None);
    }
    verify::site(&stage, keys)?;
    if !locals {
        let objects = cache.save()?;
        if op == "prepare" {
            delta.added = objects.difference(&ledger.objects).cloned().collect();
            delta.removed = ledger.objects.difference(&objects).cloned().collect();
        }
    }
    if backup.exists() {
        fs::remove_dir_all(&backup)?;
    }
    if dist.exists() {
        ensure!(
            dist.join("_headers").is_file(),
            "unexpected contents in {}",
            dist.display()
        );
        fs::rename(dist, &backup)?;
    }
    if let Err(e) = fs::rename(&stage, dist) {
        if backup.exists() {
            fs::rename(&backup, dist)?;
        }
        return Err(e.into());
    }
    if backup.exists() {
        fs::remove_dir_all(backup)?;
    }
    if op == "prepare"
        && let Blobs::Git { head, .. } = &blobs
    {
        ledger.prepare(head, delta)?;
    }
    Ok(())
}
