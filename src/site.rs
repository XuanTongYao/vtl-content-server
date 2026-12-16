use crate::{
    chunk::Cache,
    ledger::{self, Ledger, PENDING, RELEASES},
    manifest::*,
    signing::{Jws, ProductKey},
    source::{self, Blobs},
    verify,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

fn key_dir() -> Result<PathBuf> {
    if let Some(path) = env::var_os("VTL_KEYS_DIR") {
        return Ok(path.into());
    }
    Ok(env::home_dir()
        .context("home directory not found")?
        .join(".vtl-content-server/keys"))
}

pub fn run() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let op = args.first().map(String::as_str).unwrap_or("help");
    let work = Path::new(".workspace");
    fs::create_dir_all(work)?;
    let lock = fs::File::create(work.join("build.lock"))?;
    lock.try_lock()
        .context("another local operation is running")?;
    match op {
        "build" | "prepare" | "demo" => build(op, &key_dir()?),
        "gc" => Cache::load(work)?.gc(),
        "verify" => verify::site(Path::new("dist"), &key_dir()?),
        "confirm" | "discard" => ledger::resolve(
            args.get(1).context("candidate id required")?,
            op == "confirm",
        ),
        _ => bail!(
            "usage: vtl-content build | verify | gc (use npm run demo/deploy/recover for publication workflows)"
        ),
    }
}

fn write_asset(root: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, bytes)?;
    Ok(())
}

fn build(op: &str, keys: &Path) -> Result<()> {
    let demo = op == "demo";
    let (root, work, dist) = if demo {
        (
            "examples",
            Path::new(".workspace/demo"),
            Path::new(".workspace/demo/dist"),
        )
    } else {
        ("products", Path::new(".workspace"), Path::new("dist"))
    };
    let mut ledger = Ledger::default();
    if !demo {
        ensure!(
            ledger::reference(PENDING)?.is_none(),
            "pending deployment: run npm run recover"
        );
        if let Some(id) = ledger::reference(RELEASES)? {
            ledger = ledger::load(&id)?;
            ledger.previous = Some(id);
        }
    }
    let mut blobs = Blobs::open()?;
    let (head, inputs) = source::snapshot(root, &mut blobs)?;
    println!("Building {root} at {head}");
    ledger.source = head;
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
    let mut cache = Cache::load(work)?;
    let mut products = BTreeMap::<String, Vec<Package>>::new();
    for (variant, input) in inputs {
        let mut versions = Versions::default();
        for (v, entries) in input.versions {
            let mut files = Vec::with_capacity(entries.len());
            for (path, oid) in entries {
                let data = cache
                    .materialize(&oid, &mut blobs, &stage)
                    .with_context(|| format!("{}: {path}", variant.key(&v.to_string())))?;
                files.push(File { path, data });
            }
            let value = Manifest {
                schema_version: 1,
                variant: variant.clone(),
                version: v.to_string(),
                files,
            };
            let raw = serde_json::to_vec(&value)?;
            let digest = hash(&raw);
            ledger.record(variant.key(&value.version), &digest)?;
            write_asset(&stage, &manifest_path(&digest), &raw)?;
            versions.push(&v, digest);
        }
        products.entry(variant.product).or_default().push(Package {
            package: variant.package,
            platform: variant.platform,
            current: input.current,
            versions,
        });
    }
    let previous = std::mem::take(&mut ledger.indexes);
    for (product, packages) in products {
        let dir = keys.join(&product);
        let key = ProductKey::load(&dir)?;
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
        let last = previous.get(&product);
        let jws = key.sign(&dir, &bytes, last.into_iter().chain(cached.as_ref()))?;
        if last != Some(&jws) {
            println!("Changed product: {product}");
        }
        write_asset(&stage, &path, &serde_json::to_vec(&jws)?)?;
        ledger.indexes.insert(product, jws);
    }
    for removed in previous.keys().filter(|p| !ledger.indexes.contains_key(*p)) {
        println!("Removed product: {removed}");
    }
    verify::site(&stage, keys)?;
    ledger.objects = cache.save()?;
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
    if op == "prepare" {
        ledger.prepare()?;
    }
    Ok(())
}
