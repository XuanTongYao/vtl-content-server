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
params = [[".pck", ".dll"]]
```

每一步都需要 `name` 和 `params`。`name` 是内置变换名，同一包只能声明同名变换一次。`params` 按位置传参，每个参数的类型由变换定义，嵌套数组内的元素类型必须一致。`sign` 接收一个字符串数组，因此只有一个后缀时也要写成 `params = [[".pck"]]`。

## 执行范围

- 构建器分别处理每个包和平台下未被排除的版本，包括非默认版本。持久包只处理 `persistent/` 下的内容。
- 每步开始时会收到该版本的完整文件列表，路径相对于版本根目录，以 `/` 分隔。各步骤按声明顺序执行。一步完成后，新增、删除、重命名和改写的结果才会对下一步可见。
- 最终文件列表进入版本清单，原始内容仓库保持不变。构建期间新增或改写的文件共享 1 GiB 内存额度，单个文件超过剩余额度时只将超出部分写入临时文件。释放文件或完成版本处理后额度可复用。临时文件由系统在句柄关闭或进程退出时回收。最终站点及分块缓存仍正常写入磁盘。

## sign

为匹配后缀的文件生成分离式签名，保留原文件。签名文件位于同一目录，在原文件全名后追加 `.sig`。

| 输入路径 | 使用上面配置的结果 |
| --- | --- |
| `data/game.pck` | 新增 `data/game.pck.sig` |
| `插件/audio.dll` | 新增 `插件/audio.dll.sig` |
| `插件/audio.DLL` | 大小写不同，保持原样 |
| `readme.txt` | 后缀不匹配，保持原样 |

后缀数组至少包含一个带前导点的字符串。支持 `.tar.gz` 等复合后缀，禁止单独的 `.`、路径分隔符和通配符。同一文件匹配多个后缀也只签一次。没有匹配文件时跳过签名。

若指定 `.sig`，只有本步开始时已有的签名文件会参与匹配。新生成的签名不会递归签名。输出路径与原始文件或目录冲突时，构建器报告冲突路径并终止。

匹配到文件时需要产品的 [P-521 密钥对](README.md#准备签名密钥)。构建器对文件原始字节计算 SHA-512，用确定性 ECDSA 签名并用公钥复验。`.sig` 保存 ASN.1 DER 二进制签名，长度可变，不做 Base64 编码。相同私钥和相同字节产生相同签名。文件路径、版本和产品标识由签名索引及清单关联。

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

### 发布约束

启用、关闭或调整 `sign` 可能改变已发布版本的清单。普通包必须保留已发布 SemVer 版本的原清单。若变换会改变旧版本，请在 `exclude_versions` 中排除受影响的版本并发布新版本，或另建包。持久包可以在 `persistent` 版本名下更新文件和签名。
