use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use p521::SecretKey;
use pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

struct Repo(TempDir);

fn write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn success(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

impl Repo {
    fn new() -> Self {
        let repo = Self(tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap());
        for name in ["code", "content"] {
            fs::create_dir(repo.0.path().join(name)).unwrap();
        }
        repo.git(&["init", "-b", "main"]);
        repo.git(&["config", "user.name", "VTL tests"]);
        repo.git(&["config", "user.email", "test@example.invalid"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        repo.git(&["config", "core.autocrlf", "false"]);
        for (i, name) in ["game", "app"].iter().enumerate() {
            let key = SecretKey::from_slice(&[i as u8 + 1; 65]).unwrap();
            let dir = repo.0.path().join("keys").join(name);
            write(
                dir.join("private.pem"),
                key.to_pkcs8_pem(LineEnding::LF).unwrap().as_bytes(),
            );
            write(
                dir.join("public.pem"),
                key.public_key().to_public_key_pem(LineEnding::LF).unwrap(),
            );
        }
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        success(
            Command::new("git")
                .current_dir(self.0.path().join("content"))
                .args(args)
                .output()
                .unwrap(),
        )
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-m", "fixture"]);
    }

    fn put(&self, path: &str, bytes: impl AsRef<[u8]>) {
        write(self.0.path().join("content/products").join(path), bytes);
    }

    fn config(&self, path: &str, current: &str, extra: &str) {
        self.put(
            &format!("{path}/package.toml"),
            format!("schema_version=1\npackage='base'\ncurrent='{current}'\n{extra}\n"),
        );
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_vtl-content"))
            .args(args)
            .current_dir(self.0.path().join("code"))
            .env("VTL_KEYS_DIR", self.0.path().join("keys"))
            .output()
            .unwrap()
    }

    fn fails(&self, op: &str, msg: &str) {
        let result = self.run(&[op]);
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && err.contains(msg),
            "expected {msg}: {err}"
        );
    }

    fn publish(&self) {
        success(self.run(&["prepare"]));
        let id = self.git(&["rev-parse", "refs/vtl/pending"]);
        success(self.run(&["confirm", &id]));
        assert_eq!(id, self.git(&["rev-parse", "refs/vtl/releases"]));
    }

    fn raw(&self, path: &str) -> Vec<u8> {
        fs::read(self.0.path().join("code/dist").join(path)).unwrap()
    }

    fn index(&self) -> Value {
        let doc: Value = serde_json::from_slice(&self.raw("products/game/index.json")).unwrap();
        serde_json::from_slice(&B64.decode(doc["payload"].as_str().unwrap()).unwrap()).unwrap()
    }
}

#[test]
#[ignore = "creates a temporary 4 GiB Git blob, run in release mode"]
fn large_committed_file() {
    let repo = Repo::new();
    repo.config("game/base", "1.0.0", "");
    let path = "game/base/versions/1.0.0/large.bin";
    repo.put(path, []);
    let size = (1_u64 << 32) + 123;
    fs::OpenOptions::new()
        .write(true)
        .open(repo.0.path().join("content/products").join(path))
        .unwrap()
        .set_len(size)
        .unwrap();
    repo.commit();
    let summary = success(repo.run(&["build"]));
    println!("{summary}");
    assert!(summary.contains(&format!("{size} source bytes")));
    let index = repo.index();
    let sha = index["packages"][0]["versions"]["stable"][0]["manifest_sha512"]
        .as_str()
        .unwrap();
    let raw = repo.raw(&format!("manifests/{}/{sha}.json", &sha[..2]));
    let file = &serde_json::from_slice::<Value>(&raw).unwrap()["files"][0];
    assert_eq!(file["size"], size);
    assert!(file["chunks"].as_array().unwrap().len() > 256);
}

#[test]
fn grouping_git_snapshot_and_cross_product_reuse() {
    let repo = Repo::new();
    repo.config(
        "game/win",
        "1.0.0-beta.2",
        "platform='windows-x64'\nexclude_versions=['0.9.0']",
    );
    for v in [
        "0.9.0",
        "0.1.0",
        "1.0.0",
        "1.0.0-beta.2",
        "1.0.0-beta.10",
        "1.0.0+z",
        "1.0.0+a",
    ] {
        repo.put(&format!("game/win/versions/{v}/子目录/file.dat"), b"same");
    }
    for path in ["app/base", "game/base"] {
        repo.config(path, "1.0.0", "");
        repo.put(&format!("{path}/versions/1.0.0/a"), b"same");
        repo.put(&format!("{path}/versions/1.0.0/empty"), []);
    }
    repo.commit();
    repo.put("game/base/versions/1.0.0/a", "not committed");
    repo.put("game/base/versions/1.0.0/extra", "not tracked");
    let output = repo.run(&["build"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("ignoring uncommitted"));
    assert!(success(output).contains("11/20000 assets"));
    let index = repo.index();
    let pkg = &index["packages"][1];
    assert_eq!(pkg["current"], "1.0.0-beta.2");
    assert!(pkg.get("channel").is_none());
    for (group, want) in [
        ("stable", vec!["1.0.0", "0.1.0"]),
        (
            "unstable",
            vec!["1.0.0+a", "1.0.0+z", "1.0.0-beta.10", "1.0.0-beta.2"],
        ),
    ] {
        let got: Vec<_> = pkg["versions"][group]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["version"].as_str().unwrap())
            .collect();
        assert_eq!(got, want);
    }
    let app = repo.raw("products/app/index.json");
    fs::remove_file(repo.0.path().join("keys/app/private.pem")).unwrap();
    repo.config("game/win", "1.0.0", "platform='windows-x64'");
    repo.commit();
    success(repo.run(&["build"]));
    assert_eq!(repo.raw("products/app/index.json"), app);
    success(repo.run(&["verify"]));
}

#[test]
fn history_survives_exclusion_deletion_and_rollback() {
    let repo = Repo::new();
    repo.config("game/pkg", "1.0.0", "");
    let path = "game/pkg/versions/1.0.0/data";
    repo.put(path, "old");
    repo.commit();
    let original = repo.git(&["rev-parse", "HEAD"]);
    repo.publish();
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), original);
    assert!(repo.git(&["status", "--porcelain"]).is_empty());
    let old = repo.raw("products/game/index.json");
    repo.config("game/pkg", "2.0.0", "exclude_versions=['1.0.0']");
    repo.put("game/pkg/versions/2.0.0/data", "new");
    repo.commit();
    repo.publish();
    success(repo.run(&["gc"]));
    assert_eq!(
        repo.index()["packages"][0]["versions"]["stable"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    repo.config("game/pkg", "2.0.0", "");
    fs::remove_file(repo.0.path().join("content/products").join(path)).unwrap();
    repo.commit();
    repo.publish();
    repo.put(path, "replacement");
    repo.commit();
    repo.fails("build", "immutable published version");
    repo.git(&["checkout", "--detach", &original]);
    success(repo.run(&["prepare"]));
    repo.fails("build", "pending deployment");
    let id = repo.git(&["rev-parse", "refs/vtl/pending"]);
    assert!(!repo.run(&["confirm", "wrong"]).status.success());
    success(repo.run(&["discard", &id]));
    assert_eq!(repo.index()["packages"][0]["current"], "1.0.0");
    assert_eq!(
        serde_json::from_slice::<Value>(&old).unwrap()["payload"],
        serde_json::from_slice::<Value>(&repo.raw("products/game/index.json")).unwrap()["payload"]
    );
    repo.publish();
}

#[test]
fn rejects_bad_input_before_replacing_dist() {
    let repo = Repo::new();
    repo.config("game/pkg", "1.0.0", "");
    repo.put("game/pkg/versions/1.0.0/data", "ok");
    repo.commit();
    success(repo.run(&["build"]));
    let saved = repo.raw("products/game/index.json");
    for (current, extra, msg) in [
        ("1.0.0", "channel='stable'", "schema"),
        ("1.0.0", "platform=10", "schema"),
        ("1.0.0", "exclude_versions=['1.0.0']", "excluded"),
        ("1.0.0", "exclude_versions=['0.9.0']", "unknown excluded"),
        ("1.1.0", "", "missing"),
        ("v1.0.0", "", "schema"),
        ("1.0.0-beta.01", "", "schema"),
        ("1.0", "", "schema"),
        ("01.0.0", "", "schema"),
    ] {
        repo.config("game/pkg", current, extra);
        repo.commit();
        repo.fails("build", msg);
    }
    repo.config("game/pkg", "1.0.0", "");
    repo.put("game/pkg/versions/1.2.0-invalid_suffix/file", "bad");
    repo.commit();
    repo.fails("build", "invalid version");
    assert_eq!(repo.raw("products/game/index.json"), saved);
}

#[test]
fn signature_manifest_and_chunk_tampering() {
    let repo = Repo::new();
    repo.config("game/pkg", "1.0.0", "");
    repo.put("game/pkg/versions/1.0.0/data", "abc");
    repo.commit();
    success(repo.run(&["build"]));
    let index = repo.index();
    let h = index["packages"][0]["versions"]["stable"][0]["manifest_sha512"]
        .as_str()
        .unwrap();
    let manifest = format!("manifests/{}/{h}.json", &h[..2]);
    let doc: Value = serde_json::from_slice(&repo.raw(&manifest)).unwrap();
    let c = doc["files"][0]["chunks"][0]["sha512"].as_str().unwrap();
    let object = format!("objects/{}/{c}.bin", &c[..2]);
    for (path, msg) in [(&manifest, "manifest digest"), (&object, "chunk digest")] {
        let saved = repo.raw(path);
        let location = repo.0.path().join("code/dist").join(path);
        write(&location, b"corrupt");
        repo.fails("verify", msg);
        write(&location, saved);
    }
    let name = "products/game/index.json";
    let mut jws: Value = serde_json::from_slice(&repo.raw(name)).unwrap();
    jws["signature"] = Value::String(B64.encode([0; 132]));
    write(
        repo.0.path().join("code/dist").join(name),
        serde_json::to_vec(&jws).unwrap(),
    );
    repo.fails("verify", "signature");
}
