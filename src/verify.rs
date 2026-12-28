use crate::{
    chunk::MAX,
    manifest::*,
    signing::{Jws, ProductKey},
    source::{Paths, check_package, check_path, check_platform, check_product},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha512};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::Path,
};

pub const HEADERS: &[u8] = include_bytes!("../static/_headers");
const FILE_LIMIT: u64 = 25 * 1024 * 1024;
const COUNT_LIMIT: usize = 20_000;

fn scan(root: &Path, dir: &Path, assets: &mut BTreeSet<String>) -> Result<u64> {
    let mut bytes = 0;
    for item in fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        let kind = item.file_type()?;
        if kind.is_dir() {
            bytes += scan(root, &path, assets)?;
        } else {
            ensure!(kind.is_file(), "unexpected link: {}", path.display());
            let name = path
                .strip_prefix(root)?
                .to_str()
                .context("invalid asset name")?
                .replace('\\', "/");
            if name == "_headers" {
                continue;
            }
            let size = item.metadata()?.len();
            check_limits(assets.len() + 1, size).with_context(|| name.clone())?;
            bytes += size;
            assets.insert(name);
        }
    }
    Ok(bytes)
}

fn check_limits(count: usize, size: u64) -> Result<()> {
    ensure!(count <= COUNT_LIMIT, "more than 20000 assets");
    ensure!(size <= FILE_LIMIT, "asset exceeds 25 MiB");
    Ok(())
}

fn hash_hex(encoded: &str) -> Result<String> {
    let mut digest = [0; 64];
    let len = STANDARD.decode_slice(encoded, &mut digest)?;
    ensure!(len == 64, "invalid SHA-512 length");
    Ok(base16ct::lower::encode_string(&digest))
}

pub fn site(root: &Path, keys: &Path) -> Result<()> {
    let mut assets = BTreeSet::new();
    let bytes = scan(root, root, &mut assets)?;
    ensure!(
        fs::read(root.join("_headers"))? == HEADERS,
        "unexpected _headers"
    );
    let count = assets.len();
    let mut referenced = HashSet::new();
    let mut products = HashSet::new();
    let mut total = 0;
    let mut objects = 0;
    for path in assets.iter().filter(|s| s.starts_with("products/")) {
        let product = path
            .strip_prefix("products/")
            .unwrap()
            .strip_suffix("/index.json")
            .context("bad index path")?;
        check_product(product)?;
        ensure!(
            products.insert(product.to_lowercase()),
            "product directory case collision: {product}"
        );
        let jws: Jws = serde_json::from_slice(&fs::read(root.join(path))?)?;
        let key = ProductKey::load(&keys.join(product))?;
        let index: Index = serde_json::from_slice(&key.verify(&jws)?)?;
        ensure!(
            index.product == product && index.schema_version == 1 && !index.packages.is_empty(),
            "invalid index: {path}"
        );
        referenced.insert(path.clone());
        let mut seen = HashSet::new();
        for pkg in index.packages {
            check_package(&pkg.package)?;
            check_platform(&pkg.platform)?;
            let variant = Variant {
                product: product.into(),
                package: pkg.package,
                platform: pkg.platform,
            };
            ensure!(
                seen.insert((variant.package.clone(), variant.platform.clone())),
                "duplicate package"
            );
            pkg.versions.validate(&pkg.current)?;
            for release in pkg.versions.iter() {
                let sha = hash_hex(&release.manifest_sha512)?;
                let name = manifest_path(&sha);
                let raw = fs::read(root.join(&name)).with_context(|| name.clone())?;
                ensure!(hash(&raw) == sha, "manifest digest mismatch: {name}");
                referenced.insert(name);
                let manifest: Manifest = serde_json::from_slice(&raw)?;
                ensure!(
                    manifest.variant == variant
                        && manifest.version == release.version
                        && manifest.schema_version == 1
                        && !manifest.files.is_empty(),
                    "wrong manifest identity"
                );
                let mut paths = Paths::default();
                for file in &manifest.files {
                    check_path(&file.path)?;
                    paths.add(&file.path)?;
                    let mut whole = Sha512::new();
                    let mut size = 0u64;
                    for c in &file.data.chunks {
                        ensure!(
                            c.size > 0 && c.size <= MAX as u64,
                            "invalid chunk in {}",
                            file.path
                        );
                        let sha = hash_hex(&c.sha512)?;
                        let name = object_path(&sha);
                        let data = fs::read(root.join(&name)).with_context(|| name.clone())?;
                        ensure!(
                            data.len() as u64 == c.size,
                            "chunk digest/length mismatch: {name}"
                        );
                        if !referenced.contains(&name) {
                            ensure!(hash(&data) == sha, "chunk digest/length mismatch: {name}");
                            objects += 1;
                            referenced.insert(name);
                        }
                        size += c.size;
                        whole.update(&data);
                    }
                    ensure!(
                        size == file.data.size
                            && STANDARD.encode(whole.finalize()) == file.data.sha512,
                        "file digest/length mismatch: {}",
                        file.path
                    );
                    total += size;
                }
            }
        }
    }
    ensure!(!products.is_empty(), "no product index");
    ensure!(
        assets.iter().all(|p| referenced.contains(p)) && referenced.len() == count,
        "unreferenced or missing assets"
    );
    println!(
        "Verified {} product(s), {objects} unique chunks, {count}/{COUNT_LIMIT} assets, {total} source bytes, {bytes} deployed bytes.",
        products.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn free_plan_boundary() {
        assert!(check_limits(20_000, 25 * 1024 * 1024).is_ok());
        assert!(check_limits(20_001, 1).is_err());
        assert!(check_limits(1, 25 * 1024 * 1024 + 1).is_err());
    }
}
