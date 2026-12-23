use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use p521::SecretKey;
use p521::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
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

    fn tool(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_vtl-content"));
        cmd.current_dir(self.0.path().join("code"))
            .env_remove("VTL_CONTENT_DIR")
            .env_remove("VTL_KEYS_DIR");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.tool().args(args).output().unwrap()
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
fn locals_use_existing_keys_and_stay_out_of_releases() {
    let repo = Repo::new();
    let root = repo.0.path();
    let unit = root.join("content/locals/game/base");
    write(
        unit.join("package.toml"),
        "schema_version=1\npackage='base'\ncurrent='1.0.0'\n",
    );
    write(unit.join("versions/1.0.0/data"), b"local");
    repo.commit();
    let missing = root.join("missing-keys");
    let output = repo
        .tool()
        .env("VTL_KEYS_DIR", &missing)
        .arg("locals")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("public.pem"));
    assert!(!missing.exists());
    let keys = root.join("keys/game");
    let pem = fs::read(keys.join("public.pem")).unwrap();
    success(repo.run(&["locals"]));
    let dist = root.join("code/.workspace/locals/dist");
    let index = dist.join("products/game/index.json");
    let saved = fs::read(&index).unwrap();
    for (dir, ext) in [("manifests", ".json"), ("objects", ".bin")] {
        let paths = fs::read_dir(dist.join(dir))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(paths.len(), 1);
        let path = paths[0].path();
        let file = path.file_name().unwrap().to_str().unwrap();
        let hash = file.strip_suffix(ext).unwrap();
        assert_eq!(hash.len(), 128);
        assert!(
            hash.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert!(path.is_file());
    }
    fs::remove_file(keys.join("private.pem")).unwrap();
    repo.fails("locals", "private.pem");
    assert!(!keys.join("private.pem").exists());
    assert_eq!(fs::read(keys.join("public.pem")).unwrap(), pem);
    assert_eq!(fs::read(index).unwrap(), saved);
    repo.fails("build", "no committed packages under products/");
    assert!(!root.join("code/dist").exists());
    assert!(repo.git(&["for-each-ref", "refs/vtl/"]).is_empty());
}

#[test]
fn locals_read_the_worktree_without_changing_git() {
    let repo = Repo::new();
    let root = repo.0.path();
    let unit = root.join("content/locals/game/base");
    let config = unit.join("package.toml");
    let data = unit.join("versions/1.0.0/data");
    let removed = unit.join("versions/1.0.0/removed");
    let dist = root.join("code/.workspace/locals/dist");
    write(root.join("content/.gitignore"), "*.tmp\n");
    write(
        &config,
        "schema_version=1\npackage='base'\ncurrent='1.0.0'\n",
    );
    write(&data, b"original");
    write(&removed, b"obsolete");
    success(repo.run(&["locals"]));
    repo.commit();

    write(&data, b"staged");
    repo.git(&["add", "locals"]);
    write(&data, b"edited");
    fs::remove_file(&removed).unwrap();
    write(
        &config,
        "schema_version=1\npackage='base'\ncurrent='1.1.0'\n",
    );
    write(unit.join("versions/1.1.0/新文件.bin"), [0, 255, 13, 10]);
    write(unit.join("versions/1.1.0/skip.tmp"), b"ignored");
    repo.put("unfinished", b"outside locals");
    let head = repo.git(&["rev-parse", "HEAD"]);
    let status = repo.git(&["status", "--porcelain", "-uall"]);
    let staged = repo.git(&["ls-files", "--stage"]);
    success(repo.run(&["locals"]));
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(repo.git(&["status", "--porcelain", "-uall"]), status);
    assert_eq!(repo.git(&["ls-files", "--stage"]), staged);
    assert!(repo.git(&["for-each-ref", "refs/vtl/"]).is_empty());

    let raw = fs::read(dist.join("products/game/index.json")).unwrap();
    let jws: Value = serde_json::from_slice(&raw).unwrap();
    let payload = B64.decode(jws["payload"].as_str().unwrap()).unwrap();
    let index: Value = serde_json::from_slice(&payload).unwrap();
    let pkg = &index["packages"][0];
    assert_eq!(pkg["current"], "1.1.0");
    let releases = pkg["versions"]["stable"].as_array().unwrap();
    assert_eq!(releases.len(), 2);
    for (release, name, bytes) in [
        (&releases[0], "新文件.bin", &[0, 255, 13, 10][..]),
        (&releases[1], "data", &b"edited"[..]),
    ] {
        let sha = release["manifest_sha512"].as_str().unwrap();
        let raw = fs::read(dist.join(format!("manifests/{sha}.json"))).unwrap();
        let manifest: Value = serde_json::from_slice(&raw).unwrap();
        let files = manifest["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["path"], name);
        let hash = files[0]["chunks"][0]["sha512"].as_str().unwrap();
        assert_eq!(
            fs::read(dist.join(format!("objects/{hash}.bin"))).unwrap(),
            bytes
        );
    }
    write(&config, "schema_version=2\n");
    repo.fails("locals", "schema");
    assert_eq!(
        fs::read(dist.join("products/game/index.json")).unwrap(),
        raw
    );
}

#[test]
fn selected_repository_owns_the_worktree_and_release_history() {
    let repo = Repo::new();
    let other = Repo::new();
    let content = other.0.path().join("content");
    let unit = content.join("locals/game/base");
    write(
        unit.join("package.toml"),
        "schema_version=1\npackage='base'\ncurrent='1.0.0'\n",
    );
    write(unit.join("versions/1.0.0/data"), "preview");
    other.config("game/base", "1.0.0", "");
    other.put("game/base/versions/1.0.0/data", "release");
    other.commit();
    let run = |args: &[&str]| {
        success(
            repo.tool()
                .env("VTL_CONTENT_DIR", &content)
                .args(args)
                .output()
                .unwrap(),
        )
    };
    run(&["locals"]);
    run(&["prepare"]);
    let id = other.git(&["rev-parse", "refs/vtl/pending"]);
    run(&["confirm", &id]);
    assert_eq!(id, other.git(&["rev-parse", "refs/vtl/releases"]));
    assert!(repo.git(&["for-each-ref", "refs/vtl/"]).is_empty());
}

#[test]
fn only_dirty_products_block_build_and_prepare() {
    let repo = Repo::new();
    let root = repo.0.path().join("content");
    let path = "game/base/versions/1.0.0/data";
    repo.config("game/base", "1.0.0", "");
    repo.put(path, b"original");
    write(root.join(".gitignore"), "*.tmp\n");
    write(root.join("README.md"), "initial");
    repo.commit();
    write(root.join("README.md"), "edited");
    write(root.join("locals/draft"), "local");
    repo.git(&["add", "locals"]);
    repo.put("ignore.tmp", b"ignored");
    success(repo.run(&["build"]));
    repo.publish();
    let saved = repo.raw("products/game/index.json");
    let check = || {
        for op in ["build", "prepare"] {
            repo.fails(op, "uncommitted changes under products/");
        }
        assert!(repo.git(&["for-each-ref", "refs/vtl/pending"]).is_empty());
        assert_eq!(repo.raw("products/game/index.json"), saved);
    };
    repo.put("new/file", b"untracked");
    check();
    fs::remove_file(root.join("products/new/file")).unwrap();
    repo.put(path, b"edited");
    check();
    repo.git(&["add", "products"]);
    check();
    repo.put(path, b"original");
    check();
    repo.git(&["add", "products"]);
    fs::remove_file(root.join("products").join(path)).unwrap();
    check();
    success(repo.run(&["verify"]));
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
    let raw = repo.raw(&format!("manifests/{sha}.json"));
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
    let output = repo.run(&["build"]);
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
    let cache = repo.0.path().join("code/.workspace/objects");
    let other = cache.join("unrelated.bin");
    write(&other, "keep");
    assert!(success(repo.run(&["gc"])).contains("Removed 1 unreferenced"));
    assert!(other.is_file());
    assert_eq!(fs::read_dir(cache).unwrap().count(), 2);
    success(repo.run(&["verify"]));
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
fn persistent_updates_do_not_erase_semver_history() {
    let repo = Repo::new();
    let versioned = "game/base/versions/1.0.0/data";
    let persistent = "game/base/persistent/子目录/data";
    repo.config("game/base", "1.0.0", "");
    repo.put(versioned, "release");
    repo.commit();
    repo.publish();
    let original = repo.index();
    assert_eq!(original["packages"][0]["current"], "1.0.0");

    repo.git(&["rm", "--", &format!("products/{versioned}")]);
    repo.config("game/base", "persistent", "");
    repo.put(persistent, "first");
    repo.commit();
    repo.publish();
    let first = repo.index();
    let package = &first["packages"][0];
    assert_eq!(package["current"], "persistent");
    let versions = &package["versions"];
    assert_eq!(versions["unstable"], serde_json::json!([]));
    assert_eq!(versions["stable"].as_array().unwrap().len(), 1);
    assert_eq!(versions["stable"][0]["version"], "persistent");
    repo.put(persistent, "second");
    repo.commit();
    repo.publish();
    success(repo.run(&["verify"]));
    assert_ne!(
        repo.index()["packages"][0]["versions"]["stable"][0]["manifest_sha512"],
        versions["stable"][0]["manifest_sha512"]
    );

    repo.git(&["rm", "--", &format!("products/{persistent}")]);
    repo.config("game/base", "1.0.0", "");
    repo.put(versioned, "replacement");
    repo.commit();
    repo.fails("prepare", "immutable published version");
    repo.put(versioned, "release");
    repo.commit();
    repo.publish();
    assert_eq!(repo.index(), original);
}

#[test]
fn sign_matches_version_relative_globs_once_and_preserves_release_history() {
    let repo = Repo::new();
    let sign = "[[transforms]]\nname='sign'\nparams=[['**/*.pck', 'a/*', '*.tar.gz', '*.gz', '**/*.sig', '.dll', 'LICENSE', '插件/?.dll']]";
    repo.config("game/pkg", "1.0.0", sign);
    for path in [
        ".dll",
        "LICENSE",
        "a/data.pck",
        "a/nested/inner.pck",
        "a/nested/skip",
        "b.PCK",
        "c.tar.gz",
        "dir/extra.tar.gz",
        "helper.dll",
        "manual.sig",
        "插件/中文.dll",
        "插件/音.dll",
    ] {
        repo.put(&format!("game/pkg/versions/1.0.0/{path}"), path);
    }
    repo.put("game/pkg/versions/1.1.0-beta.1/empty.pck", []);
    repo.commit();
    repo.publish();
    let index = repo.index();
    let files = |group: &str| {
        let sha = index["packages"][0]["versions"][group][0]["manifest_sha512"]
            .as_str()
            .unwrap();
        let manifest: Value =
            serde_json::from_slice(&repo.raw(&format!("manifests/{sha}.json"))).unwrap();
        manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        files("stable"),
        [
            ".dll",
            ".dll.sig",
            "LICENSE",
            "LICENSE.sig",
            "a/data.pck",
            "a/data.pck.sig",
            "a/nested/inner.pck",
            "a/nested/inner.pck.sig",
            "a/nested/skip",
            "b.PCK",
            "c.tar.gz",
            "c.tar.gz.sig",
            "dir/extra.tar.gz",
            "helper.dll",
            "manual.sig",
            "manual.sig.sig",
            "插件/中文.dll",
            "插件/音.dll",
            "插件/音.dll.sig",
        ]
    );
    assert_eq!(files("unstable"), ["empty.pck", "empty.pck.sig"]);
    repo.publish();
    assert_eq!(repo.index(), index);
    assert!(repo.git(&["status", "--porcelain"]).is_empty());
    repo.config("game/pkg", "1.0.0", "");
    repo.commit();
    repo.fails("build", "immutable published version");
}

#[test]
fn toml_to_json_matches_version_relative_paths_and_preserves_release_history() {
    let repo = Repo::new();
    let configure = |pattern: &str| {
        repo.config("game/pkg", "1.0.0", &format!(
            "exclude_versions=['0.9.0']\n[[transforms]]\nname='toml_to_json'\nparams=[['{pattern}']]"
        ));
        repo.commit();
    };
    repo.put("game/pkg/versions/0.9.0/invalid.toml", "broken");
    for (name, data) in [
        (".hidden.toml", "# empty"),
        ("cfg.TOML", "unchanged"),
        ("cfg.txt", "unchanged"),
        ("dir/ui.zh.toml", "title='你好'"),
        (
            "root.toml",
            "enabled=true\n[[events]]\ndates=[2026-01-02, 12:34:56, 2026-01-02T12:34:56Z]\nvalues=[1,-2,3.5]",
        ),
    ] {
        repo.put(&format!("game/pkg/versions/1.0.0/{name}"), data);
    }
    let manifest = || {
        let index = repo.index();
        let sha = index["packages"][0]["versions"]["stable"][0]["manifest_sha512"]
            .as_str()
            .unwrap();
        let manifest: Value =
            serde_json::from_slice(&repo.raw(&format!("manifests/{sha}.json"))).unwrap();
        manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let sha = f["chunks"][0]["sha512"].as_str().unwrap();
                (
                    f["path"].as_str().unwrap().to_owned(),
                    String::from_utf8(repo.raw(&format!("objects/{sha}.bin"))).unwrap(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    configure("*.toml");
    success(repo.run(&["build"]));
    let mut expected = manifest();
    assert_eq!(expected.len(), 5);
    assert_eq!(expected[".hidden.json"], "{}");
    assert_eq!(expected["cfg.TOML"], "unchanged");
    assert_eq!(expected["cfg.txt"], "unchanged");
    assert_eq!(expected.remove("dir/ui.zh.toml").unwrap(), "title='你好'");
    assert_eq!(
        expected["root.json"],
        r#"{"enabled":true,"events":[{"dates":["2026-01-02","12:34:56","2026-01-02T12:34:56Z"],"values":[1,-2,3.5]}]}"#
    );
    expected.insert("dir/ui.zh.json".into(), r#"{"title":"你好"}"#.into());
    configure("**/*.toml");
    repo.publish();
    assert_eq!(manifest(), expected);
    configure("**/*");
    repo.publish();
    assert_eq!(manifest(), expected);
    assert!(repo.git(&["status", "--porcelain"]).is_empty());
    configure("missing/*.toml");
    repo.fails("build", "immutable published version");
    assert_eq!(manifest(), expected);
}

#[test]
fn toml_to_json_rejects_bad_config_input_and_collisions_without_replacing_dist() {
    let repo = Repo::new();
    let unit = repo.0.path().join("content/locals/game/base");
    let config = |params: &str| {
        write(
            unit.join("package.toml"),
            format!(
                "schema_version=1\npackage='base'\ncurrent='persistent'\n[[transforms]]\nname='toml_to_json'\nparams={params}\n"
            ),
        );
    };
    let path = unit.join("persistent/menu.toml");
    write(&path, "enabled=true");
    config("[['**/*.toml']]");
    success(repo.run(&["locals"]));
    let index = repo
        .0
        .path()
        .join("code/.workspace/locals/dist/products/game/index.json");
    let published = fs::read(&index).unwrap();
    for params in [
        "[]",
        "[[]]",
        "['*']",
        "[['']]",
        "[['*', 1]]",
        "[['a'],['b']]",
        r"[['dir\*.toml']]",
    ] {
        config(params);
        repo.fails("locals", "schema /transforms");
    }
    for pattern in ["bad**", "**a", "***", "dir/["] {
        config(&format!("[['*.toml', '{pattern}']]"));
        repo.fails("locals", &format!("invalid glob \"{pattern}\""));
    }
    config("[['**/*.toml']]");
    for bytes in [b"x = [".as_slice(), &[0xff]] {
        write(&path, bytes);
        repo.fails("locals", "menu.toml");
    }
    for float in ["nan", "+inf", "-inf"] {
        write(&path, format!("nested = [{{ x = {float} }}]"));
        repo.fails("locals", "non-finite float");
    }
    write(&path, "enabled=true");
    for target in ["menu.json", "menu.JSON", "menu.json/child"] {
        let conflict = unit.join("persistent").join(target);
        write(&conflict, "keep");
        repo.fails("locals", "menu.json");
        assert_eq!(fs::read(&conflict).unwrap(), b"keep");
        fs::remove_file(conflict).unwrap();
    }
    assert_eq!(fs::read(index).unwrap(), published);
}

#[test]
fn enabling_sign_requires_excluding_already_published_versions() {
    let repo = Repo::new();
    let unit = "game/base";
    repo.config(unit, "1.0.0", "");
    repo.put("game/base/versions/1.0.0/game.pck", "original");
    repo.commit();
    repo.publish();
    let original = repo.index();
    let sign = "[[transforms]]\nname='sign'\nparams=[['**/*.pck']]";
    repo.config(unit, "2.0.0", sign);
    repo.put("game/base/versions/2.0.0/game.pck", "updated");
    repo.commit();
    repo.fails("prepare", "immutable published version");
    assert_eq!(repo.index(), original);
    repo.config(
        unit,
        "2.0.0",
        &format!("exclude_versions=['1.0.0']\n{sign}"),
    );
    repo.commit();
    repo.publish();
    success(repo.run(&["gc"]));
    success(repo.run(&["verify"]));
    assert_eq!(repo.index()["packages"][0]["current"], "2.0.0");
}

#[test]
fn transform_errors_and_persistent_layout_are_checked_before_publication() {
    let repo = Repo::new();
    let unit = repo.0.path().join("content/locals/game/base");
    let config = |current: &str, extra: &str| {
        write(
            unit.join("package.toml"),
            format!("schema_version=1\npackage='base'\ncurrent='{current}'\n{extra}\n"),
        );
    };
    config("persistent", "");
    repo.fails("locals", "persistent");
    write(unit.join("persistent/a.pck"), "first");
    config("persistent", "exclude_versions=['1.0.0']");
    repo.fails("locals", "schema /exclude_versions");
    config("Persistent", "");
    repo.fails("locals", "schema");
    config("1.0.0", "");
    repo.fails("locals", "persistent");
    config("persistent", "");
    let mixed = unit.join("versions/1.0.0/a.pck");
    write(&mixed, "second");
    repo.fails("locals", "persistent");
    fs::remove_file(mixed).unwrap();
    for params in [
        "[]",
        "[[]]",
        "['*.pck']",
        "[['*.pck', 1]]",
        "[['*.pck'], ['*.txt']]",
        "[['']]",
        r"[['dir\*.pck']]",
    ] {
        config(
            "persistent",
            &format!("[[transforms]]\nname='sign'\nparams={params}"),
        );
        repo.fails("locals", "schema /transforms");
    }
    config(
        "persistent",
        "[[transforms]]\nname='sign'\nparams=[['*.pck', 'dir/**.dll']]",
    );
    repo.fails("locals", "invalid glob \"dir/**.dll\"");
    let sign = "[[transforms]]\nname='sign'\nparams=[['**/*.pck']]";
    config("persistent", &sign.replace("sign", "unknown"));
    repo.fails("locals", "schema /transforms");
    config(
        "persistent",
        &format!("{sign}\n{}", sign.replace(".pck", ".dll")),
    );
    repo.fails("locals", "duplicate transform");
    config("persistent", sign);
    let conflict = unit.join("persistent/a.pck.sig");
    write(&conflict, "original");
    repo.fails("locals", "a.pck.sig");
    assert_eq!(fs::read(&conflict).unwrap(), b"original");
    fs::remove_file(&conflict).unwrap();
    write(conflict.join("child"), "original");
    repo.fails("locals", "a.pck.sig");
    assert!(!repo.0.path().join("code/.workspace/locals/dist").exists());
}

#[test]
fn package_names_preserve_unicode_and_release_identity() {
    let repo = Repo::new();
    let package = "语音包 / Japanese #1 🎧";
    repo.put(
        "game/base/package.toml",
        format!("schema_version=1\npackage='{package}'\ncurrent='1.0.0'\n"),
    );
    let path = "game/base/versions/1.0.0/音轨.bin";
    repo.put(path, b"original");
    repo.commit();
    repo.publish();
    success(repo.run(&["verify"]));
    let index = repo.index();
    let pkg = &index["packages"][0];
    assert_eq!(pkg["package"], package);
    let hash = pkg["versions"]["stable"][0]["manifest_sha512"]
        .as_str()
        .unwrap();
    let raw = repo.raw(&format!("manifests/{hash}.json"));
    assert_eq!(
        serde_json::from_slice::<Value>(&raw).unwrap()["package"],
        package
    );
    repo.put(path, b"edited");
    repo.commit();
    repo.fails("build", "immutable published version");
}

#[test]
fn locals_reject_blank_names_and_preserve_platform_rules() {
    let repo = Repo::new();
    let locals = repo.0.path().join("content/locals");
    let config = locals.join("game/base/package.toml");
    write(locals.join("game/base/versions/1.0.0/data"), b"content");
    for package in ["", "  ", "\\t", "\u{3000}\u{a0}", "\u{0085}"] {
        write(
            &config,
            format!("schema_version=1\npackage=\"{package}\"\ncurrent='1.0.0'\n"),
        );
        let result = repo.run(&["locals"]);
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success()
                && (err.contains("schema /package") || err.contains("empty or blank package name")),
            "{package:?}: {err}"
        );
    }
    write(
        &config,
        "schema_version=1\npackage='Base'\nplatform='Win64'\ncurrent='1.0.0'\n",
    );
    repo.fails("locals", "schema /platform");
    write(
        &config,
        "schema_version=1\npackage='Base'\ncurrent='1.0.0'\n",
    );
    success(repo.run(&["locals"]));
    write(locals.join("\u{3000}/base/package.toml"), b"");
    repo.fails("locals", "invalid product directory");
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
    let manifest = format!("manifests/{h}.json");
    let doc: Value = serde_json::from_slice(&repo.raw(&manifest)).unwrap();
    let c = doc["files"][0]["chunks"][0]["sha512"].as_str().unwrap();
    let object = format!("objects/{c}.bin");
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
