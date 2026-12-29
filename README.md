# VTL Content Server

适用于 Cloudflare 免费 Worker 的内容服务器。

在本地把多个游戏或软件的版本文件构建成静态站点，使用 [Cloudflare Wrangler](https://developers.cloudflare.com/workers/wrangler/) 预览并部署到 Workers Static Assets，提供产品索引、版本清单和文件分块。

## 准备签名密钥

每个产品需要一对 P-521 密钥。如果文件和哈希值被一起替换，单靠哈希无法发现篡改。构建器用私钥签署产品索引 `index.json`，下载方用预先信任的公钥验证索引，再按索引中的 SHA-512 校验清单，最后按清单校验文件和分块。

下载方必须通过可信渠道获取产品公钥。签名无法阻止旧索引被重放，也不会加密文件。发布到站点的内容全部公开。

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
- `public.pem` 是对应的 SPKI PEM 公钥。建议为演练和正式产品使用不同的产品 ID 和密钥对。

构建命令不会生成密钥。本地演练必须为每个产品提供公钥和私钥。正式构建必须提供公钥。无法复用已有索引签名，或 `sign` 处理器匹配到文件时，还必须提供私钥。详见[文件签名](PROCESSORS.md#sign)。

为模板产品生成密钥时，将产品密钥目录作为唯一参数传给脚本。目录必须尚未创建。

```sh
node scripts/generate-keys.mjs "../keys/星际 Demo"
```

为正式产品生成密钥时，将 `星际 Demo` 换成产品目录名。构建器默认从 `../keys/<产品名>/` 读取密钥。使用其他位置时，将 `VTL_KEYS_DIR` 设为各产品密钥目录的父目录。相对路径从 `code/` 解析。

## 内容仓库

默认使用 `../content/`。运行 `npm run locals` 时，若 `VTL_CONTENT_DIR` 未设置或为空，且 `../content/` 不存在，命令会自动用 [content_template](content_template/) 初始化仓库，再继续构建。已有目录即使为空也不会自动初始化。

要在其他位置创建仓库，可在 PowerShell 中运行以下命令。已有仓库只需设置环境变量。

```powershell
$env:VTL_CONTENT_DIR = 'D:\游戏内容'
npm run init:content
```

也可用 `npm run init:content -- 'D:\游戏内容'` 单独指定初始化位置。目录参数优先于 `VTL_CONTENT_DIR`，只对本次初始化生效。相对路径从 `code/` 解析。显式初始化只接受新目录或空目录。

初始化命令复制模板、创建空的 `products/` 并执行 `git init -b main`。模板文件未暂存、未提交，可直接用于本地演练。模板不含密钥。

`locals`、`build`、`deploy` 和 `recover` 使用同一个内容仓库根目录。恢复时必须使用保存待确认记录的内容仓库。切换仓库不会改变密钥位置或构建输出目录。

构建器会清理和替换生成的文件。内容仓库和密钥都必须保存在 `code/dist/` 与 `code/.workspace/` 之外。

## 本地演练

安装 Git 2.31 或更高版本、由 rustup 管理的 Rust stable、Node.js 22.19.0 或更高版本和 npm。为 `locals/` 下的产品准备好密钥后运行以下命令。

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

- 产品名必须是合法的单层目录名，例如 `RokuRoku 测试版`。内容目录、密钥目录和索引中的产品名必须完全一致。构建器拒绝 Windows 保留设备名和非法路径字符。同一次构建中的产品目录不能仅有大小写差异。
- 包名由 `package` 指定，例如 `"语音包 / 日本語"`。包名不参与下载路径的拼接。同一产品、同一平台下的包名按原文区分大小写。
- 平台 ID 只允许小写英文字母、数字、`-` 和 `_`，首字符必须是字母或数字。

普通包的版本目录名必须符合 SemVer 2.0.0。每个版本目录必须包含至少一个普通文件。`current` 必须指向存在且未被排除的版本。

### 持久版本

需要在同一个版本名下持续更新内容时，将 `current` 设为 `"persistent"`。以模板中的 Windows 语言包为例，文件直接放在 `persistent/` 下，保留文件自身的子目录。同一包目录不能同时使用 `versions/` 和 `persistent/`。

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

正式构建读取 Git 中存储的原始字节。建议保留[模板 `.gitattributes`](content_template/.gitattributes) 中的 `**/versions/**` 和 `**/persistent/**` 规则，防止 Git 在提交时转换换行或应用文件过滤器。

## 正式构建与发布

### 本地构建与检查

正式构建前，必须提交内容仓库 `products/` 下的所有更改，否则 `npm run build` 和 `npm run deploy` 都会失败。

```powershell
npm run build                  # 生成并校验 dist/
npm run verify                 # 独立复验现有 dist/
npx wrangler deploy --dry-run  # 预检正式部署包，不上传
npm run dev                    # 本地预览 dist/，按 Ctrl+C 停止
```

正式构建包含 `products/` 下的所有产品。没有已提交的正式产品时，构建器会拒绝生成空站点。构建器在 `.workspace/staging/` 中校验签名、清单、分块和完整文件，通过后再替换 `dist/`。分块可能与缓存共用硬链接，直接编辑生成的文件可能损坏缓存。

按 [Workers Free 限制](https://developers.cloudflare.com/workers/platform/limits/#static-assets)，每个 Worker 版本最多包含 20,000 个静态资源，单个资源最大 25 MiB。构建器按产品索引、版本清单和去重后的分块计数，排除配置文件 `_headers`。

### 发布到 Cloudflare

核对 [wrangler.jsonc](wrangler.jsonc) 中的 Worker 名称，通过 `npx wrangler whoami` 确认目标账号。**`npm run deploy` 会重新读取内容仓库的 `HEAD` 并更新线上站点。** 若预检后又提交了正式内容，建议重新构建并预检。

```powershell
npx wrangler login
npx wrangler whoami
npm run deploy
```

### 发布记录

每次确认发布后，构建器都会在内容仓库中新增一个 Git 附注标签，依次命名为 `vtl/releases/1`、`vtl/releases/2`、`vtl/releases/3`。标签直接指向构建使用的内容提交。发布不会创建额外提交或改动当前分支、暂存区和工作区文件。`npm run build` 和 `npm run locals` 不创建标签。

构建器按编号依次读取标签消息中的 JSON，重建发布历史。第一条记录以空站点为起点，后续记录只保存相对于上一次确认发布的变化。

| 字段 | 内容 |
| --- | --- |
| `previous` | 上一个正式标签的对象 ID，首次为 `null` |
| `hashes` | 首次发布的 SemVer 版本及其清单哈希，已发布的版本即使下架也保留保护 |
| `indexes` | 新增或变更的产品及其完整签名索引，移除的产品标为 `null` |
| `added`、`removed` | 本次新增和不再引用的分块哈希 |

上传前，构建器将候选标签对象保存在本地引用 `refs/vtl/pending` 中，并以 `vtl-<待确认标签对象 ID>` 作为部署消息。Wrangler 返回部署版本 ID 后，构建器在同一次 Git 引用事务中创建正式标签并删除待确认引用，随后抽查线上资源。撤销只删除待确认引用。直接执行 `wrangler deploy` 会跳过发布记录和版本不可变检查。

正式标签不得删除、改名或覆盖。构建器发现编号断档或前后记录不匹配时会拒绝正式构建。若确认时编号已被占用，构建器拒绝覆盖并保留待确认记录。

## 公开格式

从产品 ID 开始，按**产品索引 → 版本清单 → 文件分块**的顺序读取。

索引里的 `manifest_sha512`、清单里的文件和分块 `sha512` 均使用标准 Base64 编码 SHA-512 的 64 个原始字节。每个值长 88 个字符，保留 `+`、`/` 和末尾的 `==`，不做额外转义。

构造资源路径时，将字段值从 Base64 解码为 64 字节，再将这些字节写成 128 个小写十六进制字符，作为下表中的 `{hex}`。公钥标识 `kid` 也使用小写十六进制。

| 请求路径 | 路径参数来源 | 缓存策略 |
| --- | --- | --- |
| `/products/{product}/index.json` | 产品 ID，例如 `星际 Demo` | `public, max-age=0, must-revalidate` |
| `/manifests/{hex}.json` | 索引中所选版本的 `manifest_sha512` | `public, max-age=31536000, immutable` |
| `/objects/{hex}.bin` | 清单中每个 `chunks[]` 元素的 `sha512` | `public, max-age=31536000, immutable` |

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
2. 验签时必须按 `protected + "." + payload` 拼接响应中的两个原始编码字符串，取 ASCII 字节作为验签输入。重新序列化 JSON 可能改变验签输入。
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
            "manifest_sha512": "W+XmaZBD06m7ZMcpnVCe+E8vz6rhF6ZVIReIkrC3zxDd1LP9kCscvoV8FDJFi7ZuOjS4pm5qE87F2+bfoCN9Ig=="
          },
          {
            "version": "1.0.0",
            "manifest_sha512": "I6Yf2nuc77JpdbFLroQ6NSSHg4IELTe7/oCTmCx+4FYBpt6X1ilblNzhDptOVx8GieiZIXM7Ti5BjO1eDxyEkg=="
          }
        ],
        "unstable": [
          {
            "version": "1.2.0+build.7",
            "manifest_sha512": "yOc9saBxc+Nj+iqdJyrOz5GgA8OTJRQROs0lSrCksXk5Xlk5WqnmD58Cte7cueCJvuVuhBPKVB8v/0AVB6XIIw=="
          },
          {
            "version": "1.2.0-beta.1",
            "manifest_sha512": "VajbxV67Rfg1gUBHWX22MiIjmTAaTP7jHhWSKXomiaK8ZQneRkUh4Tmj/Y/VWu6ZXl+dNLIW4v3uuoFrg6BNuQ=="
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
      { "version": "persistent", "manifest_sha512": "<清单的 SHA-512，标准 Base64>" }
    ],
    "unstable": []
  }
}
```

### 3. 下载并校验版本清单

将所选条目的 `manifest_sha512` 转为小写十六进制后，请求 `/manifests/{hex}.json`。**先对响应正文的原始字节计算 SHA-512，与索引字段解码后的字节比对，再解析 JSON。** 清单是普通 JSON，以下缩进仅用于展示。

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
      "sha512": "m2+01A0aPOS9CgnRsrAJs685S228qQCxk9Zg/mnYmoYv9dvwwSD+im5K7dMo7bqwP9FhLhWQ6tdJ7JXiMe04YA==",
      "chunks": [
        {
          "sha512": "m2+01A0aPOS9CgnRsrAJs685S228qQCxk9Zg/mnYmoYv9dvwwSD+im5K7dMo7bqwP9FhLhWQ6tdJ7JXiMe04YA==",
          "size": 30
        }
      ]
    }
  ]
}
```

检查 `schema_version` 为 `1`，`product`、`package`、`platform`、`version` 与索引中所选内容一致。`files` 至少有一项，按相对版本目录的路径排序，路径分隔符为 `/`。所有 `size` 的单位都是字节。

### 4. 按顺序还原文件

1. 将每个 `chunks[]` 元素的 `sha512` 转为小写十六进制后，请求 `/objects/{hex}.bin`，校验返回的原始分块与该项的 `size` 和 `sha512` 是否相符。
2. 按 `chunks` 的数组顺序拼接字节，再用文件级的 `size` 和 `sha512` 校验完整文件。空文件的 `size` 为 `0`，`chunks` 为 `[]`，无需下载分块。

上例的 `hello.txt` 只有一个分块，因此文件和分块的哈希相同。构建器对每个文件独立使用 FastCDC v2020，最小、目标平均和最大块长分别为 1、4、16 MiB（Level 1，seed 0），末块可以小于 1 MiB。

## 版本回退与发布恢复

同一产品、包和平台下，已发布的 SemVer 版本必须保持清单不变，否则正式构建会失败。发布新内容时使用新版本号。回退时将 `current` 改为已有且未排除的版本，提交后重新发布。

持久包可以直接修改 `persistent/` 下的文件，提交后重新发布。需要回退时，恢复相应文件并重新发布。允许在两种模式间切换，切换模式、删除目录或排除版本均不会解除已发布 SemVer 版本的内容保护。

如果 Cloudflare 已经上线新版本，但本机在收到响应前断网，待确认记录可用于核对本次上传并补记发布结果。待确认记录未处理前，正式构建和发布都会失败，防止覆盖可能已经上线的版本。

遇到 `pending deployment` 时，执行 `npm run recover` 查看待确认标签对象 ID 和远端部署历史。补记发布记录时必须保留对应的 `dist/`。

| 状态 | 操作 |
| --- | --- |
| 远端历史包含 `vtl-<待确认标签对象 ID>`，且该版本在线 | 执行 `npm run recover -- https://<worker>.<account>.workers.dev`，本地验证和线上抽查通过后补记发布记录 |
| 已确认本次上传从未上线 | 执行 `npm run recover -- --discard <完整待确认标签对象ID>` 清除待确认记录，再重新发布 |
| 尚不能确认是否上线 | 保留待确认记录，核对 Cloudflare 的部署历史和当前在线版本 |

如果日志已显示 `Release recorded`，随后线上抽查失败，发布记录已经生效。已确认的版本仍受保护。此时应检查部署目标和传播状态。

## 备份与缓存

备份必须包含全部 `vtl/releases/*` 标签。若遗漏最近的标签，构建器无法从本地判断历史是否完整，可能失去对应版本的保护。

使用 Git 远端时，建议在发布前同步全部正式标签，发布确认后推送内容分支和标签。以下示例使用默认目录和 `main` 分支。`git push --tags` 会推送仓库的所有标签，不包含本地待确认引用。若只想推送发布标签，可以使用 `git -C ../content push origin "refs/tags/vtl/releases/*:refs/tags/vtl/releases/*"`。

```sh
git -C ../content push origin main
git -C ../content push origin --tags
```

同一站点必须协调发布顺序。不同机器可能同时使用同一编号，推送冲突时不得强制覆盖，必须先核对远端标签和实际部署历史。

离线备份可以使用 Git bundle。以下命令保留全部引用，包括可能存在的 `refs/vtl/pending`。密钥和未提交的文件需单独备份。若有待确认部署，还必须保留对应的 `code/dist/`。

```sh
git -C ../content bundle create ../content.bundle --all
git -C ../content bundle verify ../content.bundle
```

恢复到新目录后，显式取回发布标签，核对标签对象 ID 与备份是否一致。将 `VTL_CONTENT_DIR` 指向恢复后的仓库。

```sh
git clone ../content.bundle ../content-restored
git -C ../content-restored fetch origin "refs/tags/vtl/releases/*:refs/tags/vtl/releases/*" "refs/vtl/*:refs/vtl/*"
git bundle list-heads ../content.bundle
git -C ../content-restored for-each-ref refs/tags/vtl/releases/ refs/vtl/
```

`npm run gc` 清理正式构建缓存中上次构建不再引用的分块。缓存损坏时，先确认没有待确认部署，停止预览，将 `.workspace/cache.json`、`.workspace/objects/` 和 `dist/` 移至备份位置后重新构建。

## 测试

```powershell
cargo +stable fmt --check
cargo +stable clippy --locked --all-targets -- -D warnings
npm test
cargo +stable test --release --locked -- --ignored --nocapture
```

常规测试包含临时 Git 仓库、Node.js 索引及文件验签、持久版本更新和回环 HTTP 请求。最后一条命令额外测试 1 GiB 处理器缓冲区、超过 4 GiB 的流以及 Git 大文件提交。建议预留 1 GiB 以上可用内存和至少 5 GiB 临时空间。所有测试均无需正式私钥或 Cloudflare 登录。
