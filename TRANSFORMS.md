# 文件变换

在 `package.toml` 的顶层字段之后，用 `[[transforms]]` 声明构建步骤。省略该字段或设置 `transforms = []` 即可关闭变换。使用表数组时请删除空数组声明。

```toml
schema_version = 1
package = "base"
platform = "windows-x64"
current = "1.0.0"
exclude_versions = []

[[transforms]]
name = "sign"
params = [["**/*.pck", "插件/*.dll"]]
```

每一步都需要 `name` 和 `params`。`name` 是内置变换名，同一包只能声明同名变换一次。`params` 按位置传参。`sign` 和 `toml_to_json` 都接收一个 glob 模式数组，因此只有一个模式时也要写成 `params = [["**/*.pck"]]`。

## 执行范围

- 构建器分别处理每个包和平台下未被排除的版本，包括非默认版本。持久包只处理 `persistent/` 下的内容。
- 每步开始时会收到该版本的完整文件列表，路径相对于版本根目录，以 `/` 分隔。各步骤按声明顺序执行。一步完成后，新增、删除、重命名和改写的结果才会对下一步可见。
- 最终文件列表进入版本清单，原始内容仓库保持不变。构建期间新增或改写的文件共享 1 GiB 内存额度，单个文件超过剩余额度时只将超出部分写入临时文件。释放文件或完成版本处理后额度可复用。临时文件由系统在句柄关闭或进程退出时回收。最终站点及分块缓存仍正常写入磁盘。

## glob 匹配规则

两个变换器都匹配相对于版本根目录的完整路径。模式数组至少包含一个非空字符串。任一模式匹配即可，同一文件在同一步只处理一次。没有匹配时跳过该步。

| 模式 | 匹配范围 |
| --- | --- |
| `.dll` | 仅根目录下名为 `.dll` 的文件 |
| `*.dll` | 根目录下的 `.dll` 文件 |
| `**/*.dll` | 根目录和任意层级子目录下的 `.dll` 文件 |
| `插件/*.dll` | `插件/audio.dll`，不包含 `插件/x64/audio.dll` |
| `config/**/*.toml` | `config/` 及其所有子目录下的 `.toml` 文件 |
| `lang/??.toml` | `lang/` 下文件名主体恰好有两个字符的文件 |
| `level[0-9].toml` | `level0.toml` 到 `level9.toml` |

构建器使用 [rust-lang/glob 的 Pattern](https://docs.rs/glob/0.3.4/glob/struct.Pattern.html)，开启 [`require_literal_separator`](https://docs.rs/glob/0.3.4/glob/struct.MatchOptions.html)。匹配区分大小写，通配符可匹配点开头的名称。

- 路径分隔符统一为 `/`，不接受反斜杠。不写 `versions/1.0.0/`、`persistent/` 或 `./` 前缀。
- `*` 匹配零个或多个字符，`?` 匹配一个字符，`[abc]` 匹配集合中的一个字符，`[!abc]` 匹配集合外的一个字符。它们都不能跨越 `/`。
- `**/` 匹配零层或多层目录。`**` 必须独占一个路径段。`a**`、`**.toml`、`***` 以及未闭合的 `[` 都会导致配置报错。
- 方括号也可匹配字面字符，例如 `[[]ui[]].toml` 匹配 `[ui].toml`。不支持 `{a,b}` 展开、行首 `!` 排除或正则表达式。需要多个范围时请分开列出模式。

## toml_to_json

将匹配的 UTF-8 TOML 文件替换为同目录、同名的 JSON 文件。只替换末尾的小写 `.toml`，保留其他文件。下面的配置转换版本根目录和 `config/` 下各层的 TOML 文件，然后签署所有 `.json` 文件。

```toml
[[transforms]]
name = "toml_to_json"
params = [["*.toml", "config/**/*.toml"]]

[[transforms]]
name = "sign"
params = [["**/*.json"]]
```

假设原始文件 `config/界面/menu.toml` 包含以下菜单配置。

```toml
[menu]
start = "开始"
enabled = true
```

清单中会出现 `config/界面/menu.json` 和 `config/界面/menu.json.sig`。原来的 `menu.toml` 只保留在内容仓库。签名覆盖以下紧凑 UTF-8 JSON 字节，不含末尾换行。

```json
{"menu":{"enabled":true,"start":"开始"}}
```

如果先用 `sign` 匹配 `**/*.toml` 再转换，清单会保留 `menu.toml.sig`。它只能验证原始 TOML 字节。要验证下载的 JSON，请按上例先转换再签名。

表转为对象，表数组转为对象数组，日期、时间和日期时间转为字符串。注释与排版不保留。无效 TOML、无效 UTF-8、NaN 和正负无穷会使构建失败。目标路径已存在文件或目录时也会失败，包括仅大小写不同的冲突。

构建器一次解析一个完整的 TOML 文件。解析所需的内存独立于变换输出共享的 1 GiB 额度。

## sign

为匹配的文件生成分离式签名，保留原文件。签名文件位于同一目录，在原文件全名后追加 `.sig`。可以指定任意文件，包括没有扩展名的文件。

```toml
[[transforms]]
name = "sign"
params = [["**/*.pck", "插件/*.dll", "LICENSE"]]
```

| 输入路径 | 构建结果 |
| --- | --- |
| `data/game.pck` | 新增 `data/game.pck.sig` |
| `插件/audio.dll` | 新增 `插件/audio.dll.sig` |
| `插件/video.DLL` | 扩展名大小写不同，保持原样 |
| `LICENSE` | 新增 `LICENSE.sig` |

使用 `**/*.sig` 时，只有本步开始时已有的签名文件会参与匹配。新生成的签名不会递归签名。输出路径与原始文件或目录冲突时，构建器报告冲突路径并终止。

匹配到文件时需要产品的 [P-521 密钥对](README.md#准备签名密钥)。构建器对 `sign` 这一步收到的文件字节计算 SHA-512，用确定性 ECDSA 签名并用公钥复验。`.sig` 保存 ASN.1 DER 二进制签名，长度可变，不做 Base64 编码。相同私钥和相同字节产生相同签名。文件路径、版本和产品标识由签名索引及清单关联。

签名和原文件均按普通文件分块，按清单还原后可用 Node.js 验证。将下列代码保存为 `verify.mjs`，运行 `node verify.mjs data/game.pck public.pem`。公钥应来自可信来源。

```js
import { createVerify } from 'node:crypto';
import { createReadStream, readFileSync } from 'node:fs';

const [path, publicKey] = process.argv.slice(2);
const verifier = createVerify('sha512');
for await (const chunk of createReadStream(path)) verifier.update(chunk);
const valid = verifier.verify(
  { key: readFileSync(publicKey), dsaEncoding: 'der' },
  readFileSync(path + '.sig')
);
if (!valid) throw new Error('Signature verification failed');
console.log('Verified', path);
```

## 发布约束

启用、关闭、调整或重排变换可能改变已发布版本的清单。普通包必须保留已发布 SemVer 版本的原清单。若变换会改变旧版本，请在 `exclude_versions` 中排除受影响的版本并发布新版本，或另建包。持久包可以在 `persistent` 版本名下更新文件和签名。
