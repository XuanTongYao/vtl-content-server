# 文件处理器

在 `package.toml` 的顶层字段之后，用 `[[processors]]` 按执行顺序声明文件处理器。省略该字段或设置 `processors = []` 时不执行任何处理。`[[processors]]` 与 `processors = []` 不能同时声明，否则 TOML 解析失败。

```toml
schema_version = 1
package = "base"
platform = "windows-x64"
current = "1.0.0"
exclude_versions = []

[[processors]]
name = "sign"
params = [["**/*.pck", "插件/*.dll"]]
```

每一步都必须指定 `name` 和 `params`。同一个 `package.toml` 中不能重复声明同名处理器。`params` 按位置传参，第一个参数是 glob 模式数组，即使只有一个模式也必须保留内层方括号。

| 处理器 | 参数 | 结果 |
| --- | --- | --- |
| [`validate_toml`](#validate_toml) | 模式数组、格式字典 | 检查 TOML 语法和结构，保留原始字节 |
| [`toml_to_json`](#toml_to_json) | 模式数组 | 将 TOML 文件替换为 JSON 文件 |
| [`sign`](#sign) | 模式数组 | 保留原文件并生成分离式签名 |

## 执行范围

- 构建器分别处理每个包和平台下未被排除的版本，包括非默认版本。持久包只处理 `persistent/` 下的内容。
- 每步开始时会收到该版本的完整文件列表，路径相对于版本根目录，以 `/` 分隔。各步骤按声明顺序执行。一步完成后，新增、删除、重命名和改写的结果才会对下一步可见。
- 最终文件列表进入版本清单，原始内容仓库保持不变。构建期间新增或改写的文件共享 1 GiB 内存额度，单个文件超过剩余额度时只将超出部分写入临时文件。释放文件或完成版本处理后额度可复用。临时文件由系统在句柄关闭或进程退出时回收。最终站点及分块缓存仍正常写入磁盘。

## glob 匹配规则

所有处理器都匹配相对于版本根目录的完整路径。模式数组至少包含一个模式，每个模式都必须是非空字符串。任一模式匹配即可，同一文件在同一步只处理一次。没有匹配时跳过该步。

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
- 方括号也可匹配字面字符，例如 `[[]ui[]].toml` 匹配 `[ui].toml`。不支持 `{a,b}` 展开、行首 `!` 排除或正则表达式。多个匹配范围分别写成数组中的独立模式。

## validate_toml

只检查匹配且以小写 `.toml` 结尾的文件。检查通过后，文件名、内容、注释和换行保持原样。遇到无效 UTF-8、TOML 语法错误或结构不符时立即停止构建。

例如，用下面的配置检查每个版本根目录下的 `list.toml`。

```toml
[[processors]]
name = "validate_toml"
params = [
    ["list.toml"],
    { mods = [{ name = "", desc = "", author = "", tags = [""] }] }
]
```

第二个参数用 TOML 示例值描述所需的键、类型和嵌套结构。`""` 表示任意字符串，`0` 表示整数，`0.0` 表示浮点数，`false` 表示布尔值。下面的 `list.toml` 符合该格式。

```toml
[[mods]]
name = "clock"
desc = "显示时间"
author = "Alice"
tags = ["工具", "桌面"]

[[mods]]
name = "notes"
desc = "记录便签"
author = "Bob"
tags = []
```

- 每一层的键名和大小写都必须完全一致，键的顺序不限。缺键、多键均报错，没有可选字段。`{}` 只接受空表。
- 格式字典中的每个数组必须恰好有一个样例，包括嵌套数组和表数组。即使没有匹配文件，构建器也会检查格式字典。
- 实际文件的数组可以为空，但键不能省略。非空数组中的每个元素都必须符合样例。`mods = []` 合法，`tags = ["工具", 1]` 不合法。
- 普通表和内联表等价。`[[mods]]` 与 `mods = [{ ... }]` 按相同的表数组结构检查。
- 整数与浮点数严格区分。`nan`、`+inf` 和 `-inf` 属于浮点数。日期、时间、本地日期时间、带偏移的日期时间是四种独立类型，带引号的日期文本属于字符串。

例如，把第二个模块的 `author` 改为数字，错误路径为 `$["mods"][1]["author"]`，数组下标从零开始。

要对同一文件先校验再转换，`validate_toml` 必须排在 `toml_to_json` 之前。顺序相反时，原 `.toml` 文件已被替换，校验步骤会跳过该文件。

## toml_to_json

将匹配的 UTF-8 TOML 文件替换为同目录、同名的 JSON 文件。只替换末尾的小写 `.toml`，保留其他文件。下面的配置转换版本根目录和 `config/` 下各层的 TOML 文件，然后签署所有 `.json` 文件。

```toml
[[processors]]
name = "toml_to_json"
params = [["*.toml", "config/**/*.toml"]]

[[processors]]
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

如果先用 `sign` 匹配 `**/*.toml` 再转换，清单会保留 `menu.toml.sig`。它只能验证原始 TOML 字节。要签署转换生成的 JSON，必须先转换，再用 `sign` 匹配生成的 `.json` 文件。

表转为对象，表数组转为对象数组，日期、时间和日期时间转为字符串。注释与排版不保留。无效 TOML、无效 UTF-8、NaN 和正负无穷会使构建失败。目标路径已存在文件或目录时也会失败，包括仅大小写不同的冲突。

构建器一次解析一个完整的 TOML 文件。解析所需的内存独立于处理器输出共享的 1 GiB 额度。

## sign

为匹配的文件生成分离式签名，保留原文件。签名文件位于同一目录，在原文件全名后追加 `.sig`。可以指定任意文件，包括没有扩展名的文件。

```toml
[[processors]]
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

匹配到文件时必须提供产品的 [P-521 密钥对](README.md#准备签名密钥)。构建器对 `sign` 这一步收到的文件字节计算 SHA-512，用确定性 ECDSA 签名并用公钥复验。`.sig` 保存 ASN.1 DER 二进制签名，长度可变，不做 Base64 编码。相同私钥和相同字节产生相同签名。文件路径、版本和产品标识由签名索引及清单关联。

签名和原文件均按普通文件分块，按清单还原后可用 Node.js 验证。将下列代码保存为 `verify.mjs`，运行 `node verify.mjs data/game.pck public.pem`。验签必须使用预先信任的产品公钥。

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

启用、关闭、调整或重排处理器可能改变已发布版本的清单。正式构建时，已发布的 SemVer 版本必须保持原清单不变，否则构建失败。若新配置会改变旧版本，可用 `exclude_versions` 排除受影响的版本并发布新版本，或另建包。持久包可以在 `persistent` 版本名下更新文件和签名。
