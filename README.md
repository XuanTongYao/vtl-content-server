# VTL Content Server

Rust 在本地读取隔壁 `content/` 仓库的 Git 提交，生成完整的公开静态站点。Wrangler 直接上传至 Cloudflare Workers Static Assets。站点无需 Worker 入口、数据库、管理后台或 GitHub 自动构建。

## 本地演练

使用 Git、rustup 管理的 Rust Stable、Node.js 和 npm。本项目在 Windows、Rust 1.99.1、Node.js 26 上验证。从 `code/` 执行下列命令，首次运行会下载依赖。

```powershell
npm ci
npm run demo
npm run demo:dry-run
npm run demo:dev
```

打开 Wrangler 输出的本地地址并访问 `/products/demo/index.json`。按 Ctrl+C 结束预览。示例来自 `../content/examples`，使用临时 P-521 密钥，独立输出到 `.workspace/demo/dist/`。每次演练重新生成密钥，演练完成后删除临时密钥，生成的索引签名会变化。示例不会写入正式发布历史。

## 准备正式内容

两个 Git 仓库需并排放置。只给 `code/` 配置 GitHub 远程备份，无需连接 Workers Builds。内容仓库保留在本地，使用普通 Git 并单独备份。

```text
code/
content/
  products/
    game-a/
      base-windows/
        package.toml
        versions/
          1.0.0/game.pck
          1.1.0-beta.1/game.pck
```

```toml
schema_version = 1
package = "base"
platform = "windows-x64"
current = "1.0.0"
exclude_versions = []
```

[原始清单 Schema](schema/package.schema.json) 在扫描文件前执行。产品名取自 `game-a`。包和平台组合在同一产品下必须唯一，平台默认 `any`。版本目录按 SemVer 2.0.0 命名，默认全部公开。通过完整版本号黑名单排除已有目录。发布时需明确指定一个有效的 `current`，它可以是任一稳定版或非稳定版。文件字节直接来自内容仓库的 HEAD，未提交修改会被忽略。

为每款正式产品准备一对已有的 P-521 密钥。默认读取用户主目录下的下列文件，也可将环境变量 `VTL_KEYS_DIR` 指向包含各产品子目录的密钥根目录。

```text
.vtl-content-server/keys/
  game-a/
    private.pem
    public.pem
```

使用 Node.js `generateKeyPairSync('ec', ...)` 生成的 `secp521r1` 密钥，私钥为未加密的 PKCS#8 PEM，公钥为 SPKI PEM。密钥留在两个仓库之外。使用 Windows ACL 限制私钥读取权限，另行安全备份。验证需要所有在线产品的公钥。首次构建、产品索引变更或旧签名无法复用时还需要相应私钥。

## 构建与发布

先在内容仓库确认并提交变更，再回到代码仓库。

```powershell
git -C ../content status
git -C ../content add products
git -C ../content commit -m "Publish game-a 1.0.0"
npm run build
npm run verify
npx wrangler deploy --dry-run
npm run dev
```

正式构建只读取 `products/`。没有正式产品时会拒绝生成空站点。构建器先在 `.workspace/staging/` 验证候选内容，再替换 `dist/`。请勿直接编辑生成目录，分块可能与本地缓存共用硬链接。可用 `npm run gc` 清理上次成功构建不再引用的缓存分块。

正式发布前核对 `wrangler.jsonc` 中的 Worker 名称、目标账号和站点内容。以下命令会更新真实站点。

```powershell
npx wrangler login
npx wrangler whoami
npm run deploy
```

始终使用发布命令维护版本记录。手工单独执行 Wrangler 上传会跳过本地防替换检查与记账。每次发布包含所有产品和仍然引用的资源，Wrangler 负责复用远端已有文件。发布后按已验证签名索引的精确字节、清单哈希和样本分块哈希抽查线上资源，检查缓存头，并对传播延迟重试。单次部署期间可能短暂出现新旧版本不一致。

Workers Free 每个版本最多 20,000 个静态资源，每个资源最大 25 MiB。构建器统计去重后的实际数量，排除仅用于配置的 `_headers`。平台规则见 [Workers 限制](https://developers.cloudflare.com/workers/platform/limits/) 和 [静态资源部署](https://developers.cloudflare.com/workers/static-assets/direct-upload/)。

## 公开格式

- `/products/{product}/index.json` 是 Flattened JWS JSON。受保护头固定使用 ES512，kid 是 SPKI DER 的 SHA-512。签名覆盖 Base64URL 编码的 protected 与 payload，以点连接，使用 132 字节 IEEE P1363 签名。索引采用 `max-age=0, must-revalidate`。
- 载荷包含 `schema_version`、`product` 和 `packages`。每个包包含 `package`、`platform`、`current` 和 `versions`。后者有 `stable` 与 `unstable` 两个数组，元素为 `version` 和 `manifest_sha512`。
- 稳定版必须是纯 X.Y.Z。根据项目约定，`1.0.0+build.7` 与 `1.0.0-beta.1` 都属于非稳定版。每组按 SemVer 优先级降序排列，同优先级按完整版本字符串升序排列。构建元数据参与身份判断。
- `/manifests/{前两位}/{SHA512}.json` 是独立版本清单，包含产品、包、平台、版本及按相对路径排序的文件。每个文件保存 path、size、sha512 及按原顺序排列的 chunks，每块保存 sha512 和 size。空文件的 chunks 为空数组。
- `/objects/{前两位}/{SHA512}.bin` 是未压缩原始分块。逐文件使用 FastCDC v2020，最小、目标平均、最大为 1、4、16 MiB，Level 1，seed 0。所有哈希均为 128 位小写十六进制。清单与分块可缓存一年，支持跨产品去重。
- 所有发布内容均公开。签名保证来源和完整性，不提供保密性或防回放。公钥需独立保存和分发。

## 版本回退与异常恢复

正式版本身份为产品、内容包、平台和完整版本号。一旦发布，删除目录或将版本拉黑也不能用同一个版本号替换内容。修改文件请增加版本目录。回退时将 `current` 改为已有版本并提交后重新发布。

内容仓库在 `refs/vtl/releases` 维护发布历史，在 `refs/vtl/pending` 记录正在提交的候选版本。请备份完整的内容仓库，包括两个自定义引用。普通工作分支回退不会回退发布记录。丢失发布历史将影响版本保护。

- 若 Wrangler 返回失败或意外中断，先执行 `npm run recover` 查看候选标识和远端历史。恢复期间不要更改 `dist/`。
- 已上线时执行 `npm run recover -- https://<worker>.<account>.workers.dev`，要求历史包含本次发布标识且线上抽查通过。
- 只有核实该候选从未上线时才执行 `npm run recover -- --discard <完整候选提交ID>`。这会清除待确认引用，允许重新发布。
- 已记录成功后若线上抽查仍失败，应检查目标版本和传播状态。已确认的版本继续受不可变约束。
- 恢复缓存损坏时，保留原始 Git 仓库、密钥和发布记录。在没有待确认部署的前提下，将本地缓存目录与 dist 移到单独位置并重新构建。

## 测试

```powershell
cargo +stable fmt --check
cargo +stable clippy --locked --all-targets -- -D warnings
npm test
cargo +stable test --release --locked -- --ignored --nocapture
```

常规测试包含临时 Git 仓库、Node.js 双向签名兼容性和回环 HTTP 请求。最后一条命令额外测试超过 4 GiB 的流以及真实的 Git 大文件提交，需要预留至少 5 GiB 临时空间。所有测试均无需正式私钥或 Cloudflare 登录。
