# VTL 原始内容

本仓库保存原始文件和 `package.toml`。`locals/` 用于本地演练，`products/` 用于正式发布。所有 npm 命令均在代码仓库 `code/` 下执行。

## 签名密钥

每个产品使用独立的 P-521 密钥对。构建器用 `private.pem` 签署产品索引，下载方用预先信任的 `public.pem` 验证来源和完整性。签名不会加密文件，切勿将密钥或私有数据放入内容仓库。

密钥根目录默认为相对 `code/` 的 `../keys/`，可用 `VTL_KEYS_DIR` 指定。模板产品 `星际 Demo` 需要 `../keys/星际 Demo/private.pem` 和 `../keys/星际 Demo/public.pem`。首次生成密钥的命令见代码仓库 README 的「准备签名密钥」。

## 本地与正式内容

| 内容目录 | 读取来源 | 在 `code/` 中构建 | 预览已有产物 |
| --- | --- | --- | --- |
| `locals/` | 本地工作区 | `npm run locals` | `npm run locals:dev` |
| `products/` | 当前提交（`HEAD`） | `npm run build` | `npm run dev` |

本地演练直接读取 `locals/` 中保存到磁盘的文件。新增、修改和删除无需暂存或提交。暂存后继续编辑的文件以磁盘内容为准。Git 忽略的未跟踪文件不会进入站点。

正式构建和发布只检查 `products/` 的 Git 状态。其中有未提交的更改（包括尚未暂存的修改、删除和未被 Git 忽略的新文件）时，构建会停止。其他路径的更改不影响正式构建和发布。

## 添加内容

每个版本至少需要一个普通文件。以下示例在正式内容目录中为产品 `game-a` 添加三个版本。

```text
products/game-a/base-windows/
├── package.toml
└── versions/
    ├── 0.9.0/game.pck
    ├── 1.1.0/game.pck
    └── 1.2.0-beta.1/game.pck
```

在 `package.toml` 中指定包名、平台、默认版本和要排除的版本。

```toml
schema_version = 1
package = "base"
platform = "windows-x64"
current = "1.1.0"
exclude_versions = ["0.9.0"]
processors = []
```

本例会公开 `1.1.0` 和 `1.2.0-beta.1` 下的全部已提交文件，默认版本为 `1.1.0`。`0.9.0` 保留在仓库中，索引不列出该版本。

- 产品名和包名支持 Unicode，保留原文和大小写。名称不能为空或只包含空白字符。
- 产品名取自目录名 `game-a`，必须是合法的单层目录名。同一次构建中的产品目录不能仅有大小写差异。产品目录和密钥目录使用完全相同的产品名。
- `base-windows` 仅用于组织源文件。包名由 `package` 指定，可以写成 `"语音包 / 日本語"`。同一产品下的 `package` 和 `platform` 组合必须唯一，包名区分大小写。
- `platform` 默认值为 `"any"`，只允许小写英文字母、数字、短横线和下划线，首字符必须是字母或数字。
- 版本目录名遵循 SemVer 2.0.0。纯 `X.Y.Z` 归入 `stable`，带预发布标识或构建元数据的版本归入 `unstable`。`current` 可以指向任一组中未被排除的完整版本号。
- `exclude_versions` 可省略，默认公开所有版本。每项必须对应一个现有版本目录，且不能重复。排除版本无法撤回已有下载或清除缓存。
- `processors` 是按顺序执行的文件处理器，省略或设置为 `[]` 时不执行处理器。各步骤的配置见代码仓库中的 `PROCESSORS.md`。
- `versions/` 和 `persistent/` 下的文件按原始字节存入 Git，不使用 Git LFS。仅使用普通文件和目录，避免符号链接、子模块、仅大小写不同的路径及 Windows 非法文件名。

### 持久版本与文件签名

[Windows 语言包](locals/星际%20Demo/text-windows/package.toml) 使用持久版本。将 `current` 设为 `"persistent"`，`exclude_versions` 设为 `[]` 或省略。文件直接放入 `persistent/`，无需版本号目录，同一包不能混用 `versions/`。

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

`sign` 按相对于版本根目录的 glob 模式选择文件。`**/*.txt` 匹配根目录及所有子目录下的 `.txt` 文件，`*.txt` 只匹配根目录。构建器用产品私钥签署匹配的文件。签名出现在生成的清单中，内容仓库里无需放置 `.sig`。

## 本地演练

如果本仓库位于 `code/` 的同级目录 `content/`，可直接使用默认路径。其他位置请将 `VTL_CONTENT_DIR` 设为本仓库的根目录，例如在 PowerShell 中运行 `$env:VTL_CONTENT_DIR = 'D:\游戏内容'`。相对路径从 `code/` 解析。

首次使用时运行 `npm ci`。保存 `locals/` 的更改后，运行 `npm run locals` 重新构建，再用 `npm run locals:dry-run` 预检或 `npm run locals:dev` 预览。

`locals/星际 Demo/` 用一对密钥演示两个包。

| 目录 | 包名 | 平台 | 示例 |
| --- | --- | --- | --- |
| `base/` | `base` | `any` | 默认版本为 `1.1.0`，排除 `0.9.0` |
| `text-linux/` | `语言包 zh-CN` | `linux-x64` | 中文路径 `文本/问候.txt` |
| `text-windows/` | `语言包 zh-CN` | `windows-x64` | 持久版本，与 Linux 版本共用原文分块，另生成 `文本/问候.txt.sig` |

`base` 的 `1.1.0` 和 `1.0.0` 列入稳定版，`1.2.0+build.7` 和 `1.2.0-beta.1` 列入非稳定版。将 `current` 改成 `1.0.0` 即可演练回退。

## 提交与正式构建

在本仓库根目录检查 `products/` 并提交要发布的内容。

```powershell
git status --short -- products/
git add -- products/game-a
git diff --cached --stat
git commit -m "Update package versions"
```

转到 `code/` 目录，确认 `VTL_CONTENT_DIR` 指向正确的内容仓库。运行 `npm run build` 构建，使用 `npm run verify` 复验，确认要上线时执行 `npm run deploy`。正式发布会包括 `products/` 下所有产品。

已发布的 SemVer 版本不能替换文件，切换到持久版本再切回时仍受保护。普通包更新时新增版本目录，回退时把 `current` 改为已有且未排除的版本。持久包可直接修改 `persistent/` 下的文件。更改后需要提交并重新发布。

## 备份

备份整个仓库时请保留隐藏目录 `.git/`。其中的 `refs/vtl/releases` 保存发布历史，`refs/vtl/pending` 在存在待确认部署时保存候选记录。仅恢复工作分支会遗漏这些记录。

也可用 `git bundle create <备份路径> --all` 备份所有引用及其指向的 Git 对象，用 `git bundle verify <备份路径>` 检查备份。恢复时请一并恢复上述自定义引用。未提交的文件需单独备份。
