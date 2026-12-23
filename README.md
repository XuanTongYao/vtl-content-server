# VTL Content Server

VTL 在本地把多个游戏或软件的版本文件构建成静态站点，通过 Cloudflare Workers Static Assets 提供产品索引、版本清单和文件分块。

## 准备签名密钥

每个产品需要一对 P-521 密钥。如果文件和哈希值被一起替换，单靠哈希无法发现篡改。构建器用私钥签署产品索引 `index.json`，下载方用预先信任的公钥验证索引，再按索引中的 SHA-512 校验清单，最后按清单校验文件和分块。

请独立分发公钥。签名无法阻止旧索引被重放，也不会加密文件。发布到站点的内容全部公开。

代码和内容分别由两个 Git 仓库管理。下文的命令均在 `code/` 下运行。默认目录布局如下。

```text
vtl-content-server/
├── code/                        # 在这里运行 npm 命令
├── content/
│   ├── locals/星际 Demo/        # 模板中的本地演练产品
│   └── products/                # 初始化时为空
└── keys/
    └── 星际 Demo/
        ├── private.pem
        └── public.pem
```

- `private.pem` 是未加密的 PKCS#8 PEM 私钥。限制读取权限并单独备份，切勿提交到 Git 或上传到站点。
- `public.pem` 是对应的 SPKI PEM 公钥。演练和正式产品请使用不同的产品 ID 和密钥对。

构建命令不会生成密钥。演练时每个产品都需要两个文件。正式构建始终需要公钥。生成新的索引签名或使用 [`sign` 文件处理器](PROCESSORS.md#sign) 签署文件时还需要私钥。

密钥根目录由 `VTL_KEYS_DIR` 指定，未设置或为空时使用 `../keys/`。相对路径从 `code/` 解析。若在 PowerShell 执行 `$env:VTL_KEYS_DIR = 'D:\VTL-Keys'`，则 `星际 Demo` 的密钥应放在 `D:\VTL-Keys\星际 Demo\`。

<details>
<summary>首次生成密钥（PowerShell 和 Node.js）</summary>

下面的命令为模板产品 `星际 Demo` 生成密钥。使用已有内容仓库时，将最后一行的 `'星际 Demo'` 换成 `locals/` 或 `products/` 下的实际产品目录名。若密钥目录已存在，命令会停止，避免覆盖原有密钥。

```powershell
@'
const { mkdirSync, writeFileSync } = require('node:fs');
const { join } = require('node:path');
const { generateKeyPairSync } = require('node:crypto');
const root = process.env.VTL_KEYS_DIR || '../keys';
const dir = join(root, process.argv[2]);
mkdirSync(root, { recursive: true });
mkdirSync(dir);
const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'secp521r1' });
writeFileSync(join(dir, 'private.pem'), privateKey.export({ type: 'pkcs8', format: 'pem' }), { flag: 'wx', mode: 0o600 });
writeFileSync(join(dir, 'public.pem'), publicKey.export({ type: 'spki', format: 'pem' }), { flag: 'wx' });
'@ | node --input-type=commonjs - '星际 Demo'
```

</details>

## 内容仓库

默认使用 `../content/`。运行 `npm run locals` 时，若 `VTL_CONTENT_DIR` 未设置或为空，且 `../content/` 不存在，命令会自动用 [content_template](content_template/) 初始化仓库，再继续构建。已有目录即使为空也不会自动初始化。

要在其他位置创建仓库，可在 PowerShell 中运行以下命令。已有仓库只需设置环境变量。

```powershell
$env:VTL_CONTENT_DIR = 'D:\游戏内容'
npm run init:content
```

也可用 `npm run init:content -- 'D:\游戏内容'` 单独指定初始化位置。目录参数优先于 `VTL_CONTENT_DIR`，只对本次初始化生效。相对路径从 `code/` 解析。显式初始化只接受新目录或空目录。

初始化命令会在 `main` 分支提交模板文件，并创建空的 `products/`。若 Git 身份未配置，仅首次提交使用 `VTL Content Server <vtl@example.invalid>`。模板不含密钥。

`locals`、`build`、`deploy` 和 `recover` 使用同一个内容仓库根目录。发布和恢复期间请保持仓库路径一致。切换仓库不会改变密钥位置或构建输出目录。

构建器会清理和替换生成的文件。为保护原始内容，初始化和构建时会拒绝将 `code/dist/`、`code/.workspace/` 或其子目录用作内容仓库。

## 本地演练

安装 Git、由 rustup 管理的 Rust stable、Node.js 22.19.0 或更高版本和 npm。为 `locals/` 下的产品准备好密钥后运行以下命令。

```powershell
npm ci                  # 安装锁定的依赖
npm run locals          # 构建并验证本地站点
npm run locals:dry-run  # 检查部署包，不上传
npm run locals:dev      # 启动本地预览
```

预览模板时，在 Wrangler 输出的地址后加上 `/products/%E6%98%9F%E9%99%85%20Demo/index.json`。看到 `protected`、`payload`、`signature` 三个字段即表示已读到[产品索引](#公开格式)。按 Ctrl+C 停止预览。

| 用途 | 构建命令 | 内容仓库中的来源 | 站点输出目录 |
| --- | --- | --- | --- |
| 本地演练 | `npm run locals` | 工作区的 `locals/` | `.workspace/locals/dist/` |
| 正式构建 | `npm run build` | 当前提交（`HEAD`）的 `products/` | `dist/` |

本地演练直接读取磁盘上的 `locals/`，无需暂存或提交。新增、修改和删除都会生效，Git 忽略的未跟踪文件除外。暂存后又修改的文件以磁盘内容为准。演练不会修改暂存区或发布记录。

修改 `locals/` 后重新运行 `npm run locals`。预检和预览直接使用已有产物。

## 准备正式内容

为产品 `game-a` 准备独立密钥。在内容仓库的 `products/` 下为每个包和平台组合建一个目录，放置 `package.toml` 和按版本组织的文件。

```text
products/game-a/base-windows/
├── package.toml
└── versions/
    ├── 0.9.0/game.pck
    ├── 1.1.0/game.pck
    └── 1.2.0-beta.1/game.pck
```

产品 ID 取自目录名 `game-a`。`base-windows` 用于组织源文件，公开的包名和平台由 `package.toml` 指定。

```toml
schema_version = 1
package = "base"
platform = "windows-x64"
current = "1.1.0"
exclude_versions = ["0.9.0"]
processors = []
```

上例会发布 `1.1.0` 和 `1.2.0-beta.1`，默认版本为 `1.1.0`。`0.9.0` 保留在仓库中，索引不列出该版本。

构建器按 [JSON Schema](schema/package.schema.json) 校验 TOML，拒绝未知字段。

| 字段 | 要求 | 含义 |
| --- | --- | --- |
| `schema_version` | 必填 | 固定为整数 `1` |
| `package` | 必填 | 包 ID，在同一产品下与 `platform` 组成唯一标识 |
| `platform` | 默认 `"any"` | 平台 ID |
| `current` | 必填 | 未被排除的完整版本号，或小写的 `"persistent"` |
| `exclude_versions` | 默认 `[]` | 从索引中排除的版本，每项必须有对应目录且不能重复。持久包只允许空数组 |
| `processors` | 默认 `[]` | 按声明顺序执行的[文件处理器](PROCESSORS.md)，可[校验 TOML 结构](PROCESSORS.md#validate_toml)、[转换为 JSON](PROCESSORS.md#toml_to_json) 和[签名](PROCESSORS.md#sign) |

产品名和包名支持 Unicode，保留原文和大小写。名称不能为空或只包含空白字符。

- 产品名必须是合法的单层目录名，例如 `RokuRoku 测试版`。内容目录、密钥目录和索引中的产品名应完全一致。避免使用操作系统保留名和非法字符。同一次构建中的产品目录不能仅有大小写差异。
- 包名由 `package` 指定，例如 `"语音包 / 日本語"`。包名不参与下载路径的拼接。同一产品、同一平台下的包名按原文区分大小写。
- 平台 ID 只允许小写英文字母、数字、`-` 和 `_`，首字符必须是字母或数字。

普通包的版本目录名遵循 SemVer 2.0.0，每个目录至少包含一个普通文件。

### 持久版本

需要在同一个版本名下持续更新内容时，将 `current` 设为 `"persistent"`。以模板中的 Windows 语言包为例，文件直接放在 `persistent/` 下，保留文件自身的子目录。一个包目录只使用 `versions/` 或 `persistent/` 其中一种布局。

```text
text-windows/
├── package.toml
└── persistent/
    └── 文本/问候.txt
```

```toml
schema_version = 1
package = "语言包 zh-CN"
platform = "windows-x64"
current = "persistent"
exclude_versions = []

[[processors]]
name = "sign"
params = [["**/*.txt"]]
```

`persistent/` 至少要有一个普通文件。`exclude_versions` 可以省略。`sign` 使用[相对版本根目录的 glob 模式](PROCESSORS.md#glob-匹配规则)。`**/*.txt` 匹配所有层级的 `.txt` 文件，`*.txt` 只匹配根目录。上例的清单包含 `文本/问候.txt` 和 `文本/问候.txt.sig`，原始内容目录只保留前者。

正式构建读取 Git 中的原始字节。请确保内容仓库的 `.gitattributes` 包含[模板](content_template/.gitattributes)中的 `**/versions/**` 和 `**/persistent/**` 规则，避免提交时转换换行或应用文件过滤器。

## 正式构建与发布

### 提交内容并在本地检查

`npm run build` 和 `npm run deploy` 都要求内容仓库的 `products/` 没有未提交的更改。已暂存的更改、未暂存的修改或删除，以及未被 Git 忽略的新文件都会阻止构建。`products/` 以外的更改（如 `locals/` 和仓库根目录的 `README.md`）不影响正式构建和发布。

在 `code/` 下检查和提交正式内容。提交前核对暂存区，确认只包含预期的变更。

```powershell
$content = if ($env:VTL_CONTENT_DIR) { $env:VTL_CONTENT_DIR } else { '../content' }
git -C $content status --short -- products/
git -C $content add -- products/game-a
git -C $content diff --cached --stat
git -C $content commit -m "Prepare game-a 1.1.0"
npm run build                  # 生成并校验 dist/
npm run verify                 # 独立复验现有 dist/
npx wrangler deploy --dry-run  # 预检正式部署包，不上传
npm run dev                    # 本地预览 dist/，按 Ctrl+C 停止
```

正式构建包含 `products/` 下的所有产品。没有已提交的正式产品时，构建器会拒绝生成空站点。构建器在 `.workspace/staging/` 中校验签名、清单、分块和完整文件，通过后再替换 `dist/`。请勿编辑生成的文件，分块可能与缓存共用硬链接。

按 [Workers Free 限制](https://developers.cloudflare.com/workers/platform/limits/#static-assets)，每个 Worker 版本最多包含 20,000 个静态资源，单个资源最大 25 MiB。构建器按产品索引、版本清单和去重后的分块计数，排除配置文件 `_headers`。

### 发布到 Cloudflare

核对 [wrangler.jsonc](wrangler.jsonc) 中的 Worker 名称，通过 `npx wrangler whoami` 确认目标账号。**`npm run deploy` 会重新读取内容仓库的 `HEAD` 并更新线上站点。** 若预检后又提交了内容，请重新检查。

```powershell
npx wrangler login
npx wrangler whoami
npm run deploy
```

发布命令会检查已发布版本是否被修改，记录待发布内容，再调用 Wrangler 上传。直接执行 `wrangler deploy` 会跳过这些保护。Wrangler 返回部署版本 ID 后，脚本先记录发布成功，再比对线上各产品索引的原始字节，抽查清单、分块和缓存头。部署传播期间检查会自动重试。

## 公开格式

从产品 ID 开始，按**产品索引 → 版本清单 → 文件分块**的顺序读取。所有 SHA-512 值都用 128 个小写十六进制字符表示。

| 请求路径 | 路径参数来源 | 缓存策略 |
| --- | --- | --- |
| `/products/{product}/index.json` | 产品 ID，例如 `星际 Demo` | `public, max-age=0, must-revalidate` |
| `/manifests/{manifest_sha512}.json` | 索引中所选版本的 `manifest_sha512` | `public, max-age=31536000, immutable` |
| `/objects/{sha512}.bin` | 清单中每个 `chunks[]` 元素的 `sha512` | `public, max-age=31536000, immutable` |

### 1. 获取并验证产品索引

构造请求 URL 时，只对 `{product}` 这个路径段做一次 UTF-8 百分号编码。例如，产品名 `星际 Demo` 对应以下请求路径。

```text
/products/%E6%98%9F%E9%99%85%20Demo/index.json
```

磁盘目录名、密钥目录名和 JSON 中的 `product` 都使用原文 `星际 Demo`。验签后用原文比对产品名。

索引请求返回 [Flattened JWS](https://www.rfc-editor.org/rfc/rfc7515#section-7.2.2)。三个字段都是无 `=` 填充的 Base64URL 字符串。以下两个示例用尖括号标出占位值。

```json
{
  "protected": "<编码后的受保护头>",
  "payload": "<编码后的产品索引>",
  "signature": "<编码后的签名>"
}
```

解码 `protected` 后得到以下 JSON。

```json
{
  "alg": "ES512",
  "kid": "<产品公钥的 SPKI DER 字节的 SHA-512>"
}
```

1. 确认 `alg` 为 `ES512`。将预先信任的产品公钥导出为 SPKI DER，计算其 SHA-512 并与 `kid` 比对。直接对 PEM 文本求哈希会得到不同的值。
2. 将响应中的两个**原始编码字符串**按 `protected + "." + payload` 拼接，取 ASCII 字节作为验签输入。不要重新序列化 JSON。
3. 解码 `signature`，用产品公钥按 [ES512](https://www.rfc-editor.org/rfc/rfc7518#section-3.4) 验签。签名为 132 字节的 IEEE P1363 格式，依次为各占 66 字节的 `R` 和 `S`。

### 2. 从索引中选择版本

验签通过后解码 `payload`。下面节选了模板产品 `星际 Demo` 的 `base` 包，保留了完整的清单哈希。

```json
{
  "schema_version": 1,
  "product": "星际 Demo",
  "packages": [
    {
      "package": "base",
      "platform": "any",
      "current": "1.1.0",
      "versions": {
        "stable": [
          {
            "version": "1.1.0",
            "manifest_sha512": "2f8549588df5c33259180c55e43a2d23fa4640e2621a257c9eea854e518a88a3d5767d03b532bb91cffda269debf2ddb2bb2e14d53794b6370352d58fd879151"
          },
          {
            "version": "1.0.0",
            "manifest_sha512": "879bd9269b88dcf0faa6df5405f67b6cc7f21a9b16dade59d81daa521b1b4d21dab312ab7fc183e4a13428a972745b7f828fdf7ced0f5bf1c485612dfd965652"
          }
        ],
        "unstable": [
          {
            "version": "1.2.0+build.7",
            "manifest_sha512": "a58d143e574ac4638701b540ca0a3a46ed9ec0c2530e038896e98a45a4edaa195fee14423a03818be557c0da75ac38f512d323efa30320adb425ffd85a7d1ab5"
          },
          {
            "version": "1.2.0-beta.1",
            "manifest_sha512": "68139f3c9ab82c022997628c996a47f7ecdf17d35693a9a3657258ecfbf1e3a293d3e8734e14eeb0ac60c4918f54c6112b02dfc18815277bc3aa26828f107c73"
          }
        ]
      }
    }
  ]
}
```

确认 `schema_version` 为 `1`，`product` 与请求的产品 ID 一致。按 `package` 和 `platform` 找到目标包，再在两个数组中查找 `version` 与 `current` 完全相同的条目。上例中，`base` 在 `any` 平台的默认版本是 `1.1.0`。

- 普通包的 `stable` 只收录纯 `X.Y.Z`，带预发布标识或构建元数据的版本都在 `unstable` 中。
- 各组按 SemVer 优先级降序排列，同优先级按完整版本字符串升序排列。匹配时保留 `+` 后的构建元数据。
- `current` 由发布者指定，可以指向任一组。不要用数组首项推断默认版本。

`current` 为 `"persistent"` 时，该包是持久包。`stable` 中唯一条目的 `version` 和独立清单的 `version` 均为 `"persistent"`，`unstable` 始终为空。判断内容是否更新时比较 `manifest_sha512`。下例用尖括号标出随内容变化的哈希。

```json
{
  "package": "语言包 zh-CN",
  "platform": "windows-x64",
  "current": "persistent",
  "versions": {
    "stable": [
      { "version": "persistent", "manifest_sha512": "<清单的 SHA-512>" }
    ],
    "unstable": []
  }
}
```

### 3. 下载并校验版本清单

用所选条目的 `manifest_sha512` 请求 `/manifests/{manifest_sha512}.json`。**先对响应正文的原始字节计算 SHA-512，与索引中的值比对，再解析 JSON。** 清单是普通 JSON，以下缩进仅用于展示。

```json
{
  "schema_version": 1,
  "product": "星际 Demo",
  "package": "base",
  "platform": "any",
  "version": "1.1.0",
  "files": [
    {
      "path": "hello.txt",
      "size": 30,
      "sha512": "9b6fb4d40d1a3ce4bd0a09d1b2b009b3af394b6dbca900b193d660fe69d89a862ff5dbf0c120fe8a6e4aedd328edbab03fd1612e1590ead749ec95e231ed3860",
      "chunks": [
        {
          "sha512": "9b6fb4d40d1a3ce4bd0a09d1b2b009b3af394b6dbca900b193d660fe69d89a862ff5dbf0c120fe8a6e4aedd328edbab03fd1612e1590ead749ec95e231ed3860",
          "size": 30
        }
      ]
    }
  ]
}
```

检查 `schema_version` 为 `1`，`product`、`package`、`platform`、`version` 与索引中所选内容一致。`files` 至少有一项，按相对版本目录的路径排序，路径分隔符为 `/`。所有 `size` 的单位都是字节。

### 4. 按顺序还原文件

1. 对每个 `chunks[]` 元素，请求 `/objects/{sha512}.bin`，校验返回的原始分块与该项的 `size` 和 `sha512` 是否相符。
2. 按 `chunks` 的数组顺序拼接字节，再用文件级的 `size` 和 `sha512` 校验完整文件。空文件的 `size` 为 `0`，`chunks` 为 `[]`，无需下载分块。

上例的 `hello.txt` 只有一个分块，因此文件和分块的哈希相同。构建器对每个文件独立使用 FastCDC v2020，最小、目标平均和最大块长分别为 1、4、16 MiB（Level 1，seed 0），末块可以小于 1 MiB。

## 版本回退与发布恢复

同一产品、包和平台下，已发布的 SemVer 版本始终对应同一份清单。更新文件时请新增版本目录。回退时将 `current` 改为已有且未排除的版本，提交后重新发布。

持久包可以直接修改 `persistent/` 下的文件，提交后重新发布。需要回退时，恢复相应文件并重新发布。允许在两种模式间切换，切换模式、删除目录或排除版本均不会解除已发布 SemVer 版本的内容保护。

若上传中断或构建提示 `pending deployment`，请保留 `dist/`，执行 `npm run recover` 查看候选提交 ID 和远端部署历史。根据结果选择操作。

| 状态 | 操作 |
| --- | --- |
| 远端历史包含 `vtl-<候选提交 ID>`，且该版本在线 | 执行 `npm run recover -- https://<worker>.<account>.workers.dev`，本地验证和线上抽查通过后补记发布记录 |
| 已确认该候选从未上线 | 执行 `npm run recover -- --discard <完整候选提交ID>` 清除待确认记录，再重新发布 |
| 尚不能确认是否上线 | 保留待确认记录，核对 Cloudflare 的部署历史和当前在线版本 |

如果日志已显示 `Release recorded`，随后线上抽查失败，发布记录已经生效。请检查部署目标和传播状态，已确认的版本仍受保护。

## 备份与缓存

- 代码仓库可以推送到 GitHub 备份。请另行备份密钥和完整的内容仓库，保留 `.git/` 中的发布历史 `refs/vtl/releases` 和可能存在的待确认记录 `refs/vtl/pending`。仅备份工作分支会遗漏版本保护所需的记录。
- `npm run gc` 清理正式构建缓存中上次构建不再引用的分块。缓存损坏时，先确认没有待确认部署，停止预览，将 `.workspace/cache.json`、`.workspace/objects/` 和 `dist/` 移至备份位置后重新构建。

## 测试

```powershell
cargo +stable fmt --check
cargo +stable clippy --locked --all-targets -- -D warnings
npm test
cargo +stable test --release --locked -- --ignored --nocapture
```

常规测试包含临时 Git 仓库、Node.js 索引及文件验签、持久版本更新和回环 HTTP 请求。最后一条命令额外测试 1 GiB 处理器缓冲区、超过 4 GiB 的流以及 Git 大文件提交。请预留 1 GiB 以上可用内存和至少 5 GiB 临时空间。所有测试均无需正式私钥或 Cloudflare 登录。
