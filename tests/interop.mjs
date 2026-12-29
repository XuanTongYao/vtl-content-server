import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash, createVerify, sign, verify } from 'node:crypto';
import { copyFileSync, createReadStream, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { join, resolve } from 'node:path';
import { checkSite } from '../scripts/check.mjs';

const target = resolve(process.env.CARGO_TARGET_DIR || 'target');
const binary = join(target, 'debug', 'vtl-content' + (process.platform === 'win32' ? '.exe' : ''));
const initScript = resolve('scripts/init-content.mjs');
const hashHex = encoded => Buffer.from(encoded, 'base64').toString('hex');

function workspace(t) {
  const root = mkdtempSync(join(target, 'tmp', 'interop-'));
  t.after(() => rmSync(root, { recursive: true, force: true, maxRetries: 3 }));
  const code = join(root, 'code');
  mkdirSync(code);
  return { root, code };
}

function createKeys(keys) {
  execFileSync(process.execPath, ['scripts/generate-keys.mjs', keys]);
  return {
    publicKey: readFileSync(join(keys, 'public.pem')),
    privateKey: readFileSync(join(keys, 'private.pem'))
  };
}

function templateWorkspace(t) {
  const { root, code } = workspace(t);
  const env = { ...process.env, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: join(root, 'gitconfig') };
  for (const key of ['GIT_AUTHOR_NAME', 'GIT_AUTHOR_EMAIL', 'GIT_COMMITTER_NAME', 'GIT_COMMITTER_EMAIL']) {
    delete env[key];
  }
  delete env.VTL_CONTENT_DIR;
  delete env.VTL_KEYS_DIR;
  const init = (...args) => execFileSync(process.execPath, [initScript, ...args], { cwd: code, env, stdio: 'pipe' });
  return { root, code, env, init };
}

test('key generation uses only the requested directory and never overwrites a key pair', t => {
  const { root, code, env } = templateWorkspace(t);
  env.VTL_KEYS_DIR = join(root, 'unused');
  mkdirSync(join(code, 'scripts'));
  for (const file of ['generate-keys.mjs', 'build-paths.mjs']) {
    copyFileSync(join('scripts', file), join(code, 'scripts', file));
  }
  const generate = (...args) => execFileSync(process.execPath, ['scripts/generate-keys.mjs', ...args],
    { cwd: code, env, stdio: 'pipe' });
  assert.throws(() => generate(), /Usage/);
  assert.throws(() => generate('one', 'two'), /Usage/);
  for (const path of ['dist/demo', '.workspace/locals/staging/demo']) {
    assert.throws(() => generate(path), /outside build directories/);
    assert.ok(!existsSync(join(code, path)));
  }
  const dir = '../keys/星际 Demo';
  generate(dir);
  assert.ok(!existsSync(env.VTL_KEYS_DIR));
  const pair = () => ['private.pem', 'public.pem'].map(file => readFileSync(join(code, dir, file), 'utf8'));
  const before = pair();
  assert.match(before[0], /^-----BEGIN PRIVATE KEY-----/);
  assert.match(before[1], /^-----BEGIN PUBLIC KEY-----/);
  assert.throws(() => generate(dir), /EEXIST/);
  assert.deepEqual(pair(), before);
});

test('explicit initialization honors path priority and refuses to overwrite files', t => {
  const { root, env, init } = templateWorkspace(t);
  const custom = join(root, '测试 content');
  const chosen = join(root, 'chosen');
  writeFileSync(env.GIT_CONFIG_GLOBAL, '[user]\nname = VTL tests\nemail = test@example.invalid\n');
  env.VTL_CONTENT_DIR = '../测试 content';
  init('--if-missing');
  assert.ok(!existsSync(custom) && !existsSync(join(root, 'content')));
  mkdirSync(chosen);
  init(chosen);
  assert.ok(existsSync(join(chosen, '.git', 'HEAD')) && !existsSync(custom));
  init();
  assert.ok(existsSync(join(custom, '.git', 'HEAD')));
  for (const dir of [chosen, custom]) {
    assert.equal(execFileSync('git', ['-C', dir, 'for-each-ref']).length, 0);
    assert.equal(execFileSync('git', ['-C', dir, 'ls-files']).length, 0);
  }
  const readme = join(custom, 'README.md');
  writeFileSync(readme, 'keep');
  assert.throws(() => init(), /new or empty directory/);
  assert.equal(readFileSync(readme, 'utf8'), 'keep');
  assert.ok(!existsSync(join(root, 'content')));
});

test('initialization isolates Git paths and copies even globally ignored files', t => {
  const { root, env, init } = templateWorkspace(t);
  const content = join(root, 'content');
  const ignore = join(root, 'ignore');
  writeFileSync(ignore, '*.txt\n');
  writeFileSync(env.GIT_CONFIG_GLOBAL, '[core]\nexcludesFile = "' + ignore.replaceAll('\\', '/') + '"\n');
  env.GIT_DIR = join(root, 'external-git');
  env.GIT_INDEX_FILE = join(root, 'external-index');
  init();
  assert.ok(!existsSync(env.GIT_DIR) && !existsSync(env.GIT_INDEX_FILE));
  const file = 'locals/星际 Demo/base/versions/1.1.0/hello.txt';
  assert.deepEqual(readFileSync(join(content, file)), readFileSync(join('content_template', file)));
});

test('failed git init leaves both missing and empty destinations ready for retry', t => {
  const { root, env, init } = templateWorkspace(t);
  const content = join(root, 'content');
  writeFileSync(env.GIT_CONFIG_GLOBAL, '[invalid\n');
  assert.throws(() => init('--if-missing'));
  assert.ok(!existsSync(content));
  mkdirSync(content);
  assert.throws(() => init());
  assert.deepEqual(readdirSync(content), []);
  writeFileSync(env.GIT_CONFIG_GLOBAL, '');
  init();
  assert.ok(existsSync(join(content, '.git', 'HEAD')));
});

test('initialization and builds keep content repositories out of replaceable directories', t => {
  const { code, env, init } = templateWorkspace(t);
  for (const path of ['.workspace/locals/staging', '.workspace/objects', 'dist/subdir']) {
    env.VTL_CONTENT_DIR = path;
    assert.throws(() => init(), /outside build directories/);
    const dir = join(code, path);
    assert.ok(!existsSync(dir));
    mkdirSync(dir, { recursive: true });
    execFileSync('git', ['init', '-q', '-b', 'main'], { cwd: dir, env });
    const head = join(dir, '.git', 'HEAD');
    const saved = readFileSync(head);
    if (path === '.workspace/objects') {
      assert.throws(() => execFileSync(binary, ['gc'], { cwd: code, env, stdio: 'pipe' }), /outside build directories/);
    }
    for (const op of ['locals', 'build', 'prepare']) {
      assert.throws(() => execFileSync(binary, [op], { cwd: code, env, stdio: 'pipe' }), /outside build directories/);
      assert.deepEqual(readFileSync(head), saved);
    }
  }
});

test('builds reject key directories before removing or replacing any outputs', t => {
  const { code, env, init } = templateWorkspace(t);
  init();
  for (const path of ['dist', '.workspace/staging', '.workspace/previous',
    '.workspace/locals/dist', '.workspace/locals/staging', '.workspace/locals/previous']) {
    env.VTL_KEYS_DIR = join(path, 'keys');
    const dir = join(code, env.VTL_KEYS_DIR, '星际 Demo');
    mkdirSync(dir, { recursive: true });
    const key = join(dir, 'private.pem');
    writeFileSync(key, 'keep');
    for (const op of ['locals', 'build', 'prepare']) {
      assert.throws(() => execFileSync(binary, [op], { cwd: code, env, stdio: 'pipe' }),
        /key directory must be outside build directories/);
      assert.equal(readFileSync(key, 'utf8'), 'keep');
    }
  }
});

test('automatic initialization leaves a buildable template untracked without Git identity', async t => {
  const { root, code, env, init } = templateWorkspace(t);
  const content = join(root, 'content');
  const git = (...args) => execFileSync('git', args, { cwd: content, env, encoding: 'utf8' }).trim();
  init('--if-missing');
  assert.equal(git('branch', '--show-current'), 'main');
  assert.equal(git('for-each-ref'), '');
  assert.equal(git('ls-files'), '');
  assert.ok(!existsSync(env.GIT_CONFIG_GLOBAL));
  assert.doesNotMatch(git('config', '--local', '--list'), /user\.(name|email)=/);
  const status = git('status', '--porcelain');
  assert.match(status, /\?\? locals\//);
  assert.deepEqual(readdirSync(join(content, 'products')), []);
  assert.ok(!existsSync(join(root, 'keys')));
  const product = '星际 Demo';
  const { publicKey } = createKeys(join(root, 'keys', product));
  const dist = join(code, '.workspace/locals/dist');
  execFileSync(binary, ['locals'], { cwd: code, env });
  const jws = JSON.parse(readFileSync(join(dist, 'products', product, 'index.json')));
  const { packages } = JSON.parse(Buffer.from(jws.payload, 'base64url'));
  assert.deepEqual(packages.map(p => [p.package, p.platform]), [
    ['base', 'any'], ['语言包 zh-CN', 'linux-x64'], ['语言包 zh-CN', 'windows-x64']
  ]);
  const base = packages[0];
  for (const pkg of packages) {
    assert.deepEqual(Object.keys(pkg).sort(), ['current', 'package', 'platform', 'versions']);
  }
  assert.equal(base.current, '1.1.0');
  assert.deepEqual(base.versions.stable.map(r => r.version), ['1.1.0', '1.0.0']);
  assert.deepEqual(base.versions.unstable.map(r => r.version), ['1.2.0+build.7', '1.2.0-beta.1']);
  assert.equal(readdirSync(join(dist, 'manifests')).length, 6);
  assert.equal(readdirSync(join(dist, 'objects')).length, 6);
  const windows = packages[2];
  assert.equal(windows.current, 'persistent');
  assert.deepEqual(windows.versions.unstable, []);
  assert.deepEqual(windows.versions.stable.map(r => r.version), ['persistent']);
  const sha = hashHex(windows.versions.stable[0].manifest_sha512);
  const manifest = JSON.parse(readFileSync(join(dist, 'manifests', sha + '.json')));
  assert.equal(manifest.version, 'persistent');
  assert.deepEqual(manifest.files.map(f => f.path), ['文本/问候.txt', '文本/问候.txt.sig']);
  const signature = readFileSync(join(dist, 'objects', hashHex(manifest.files[1].chunks[0].sha512) + '.bin'));
  const input = join(content, 'locals', product, 'text-windows', 'persistent', '文本/问候.txt');
  const verifier = createVerify('sha512');
  for await (const chunk of createReadStream(input)) verifier.update(chunk);
  assert.ok(verifier.verify({ key: publicKey, dsaEncoding: 'der' }, signature));
  assert.ok(!verify('sha512', Buffer.from('changed'), { key: publicKey, dsaEncoding: 'der' }, signature));
  assert.ok(!existsSync(input + '.sig'));
  assert.equal(git('status', '--porcelain'), status);
  execFileSync(binary, ['locals'], { cwd: code, env });
  assert.deepEqual(JSON.parse(readFileSync(join(dist, 'products', product, 'index.json'))), jws);
  writeFileSync(join(content, 'README.md'), 'keep');
  init('--if-missing');
  assert.equal(git('for-each-ref'), '');
  assert.equal(git('ls-files'), '');
  assert.equal(readFileSync(join(content, 'README.md'), 'utf8'), 'keep');
});

test('validate_toml, toml_to_json and sign operate on the files present at each step', t => {
  const { root, code, env } = templateWorkspace(t);
  const content = join(root, 'content');
  execFileSync('git', ['init', '-q', '-b', 'main', content], { env });
  const product = 'game';
  const { publicKey } = createKeys(join(root, 'keys', product));
  const unit = join(content, 'locals', product, 'menu');
  const dir = join(unit, 'persistent', 'config', '界面');
  mkdirSync(dir, { recursive: true });
  const source = '[menu]\nstart = "开始"\nenabled = true\n';
  writeFileSync(join(dir, 'menu.toml'), source);
  const validate = '[[processors]]\nname="validate_toml"\nparams=[["**/*.toml"], {menu={enabled=false,start=""}}]';
  const convert = '[[processors]]\nname="toml_to_json"\nparams=[["**/*.toml", "config/**/*.toml"]]';
  const signFiles = '[[processors]]\nname="sign"\nparams=[["config/**/*.json", "config/**/*.toml"]]';
  const dist = join(code, '.workspace/locals/dist');
  const json = '{"menu":{"enabled":true,"start":"开始"}}';
  for (const [steps, ext, signed] of [
    [[validate, convert, signFiles], 'json', json],
    [[signFiles, validate, convert], 'toml', source]
  ]) {
    writeFileSync(join(unit, 'package.toml'),
      'schema_version=1\npackage="menu"\ncurrent="persistent"\n' + steps.join('\n'));
    execFileSync(binary, ['locals'], { cwd: code, env });
    const { payload } = JSON.parse(readFileSync(join(dist, 'products', product, 'index.json')));
    const { packages } = JSON.parse(Buffer.from(payload, 'base64url'));
    const sha = hashHex(packages[0].versions.stable[0].manifest_sha512);
    const { files } = JSON.parse(readFileSync(join(dist, 'manifests', sha + '.json')));
    assert.deepEqual(files.map(f => f.path), ['config/界面/menu.json', `config/界面/menu.${ext}.sig`]);
    const [output, signature] = files.map(file => Buffer.concat(
      file.chunks.map(c => readFileSync(join(dist, 'objects', hashHex(c.sha512) + '.bin')))
    ));
    assert.equal(output.toString(), json);
    assert.ok(verify('sha512', Buffer.from(signed), { key: publicKey, dsaEncoding: 'der' }, signature));
    assert.equal(readFileSync(join(dir, 'menu.toml'), 'utf8'), source);
    assert.deepEqual(readdirSync(dir), ['menu.toml']);
  }
});

test('automatic initialization skips existing directories, including empty ones', t => {
  const { root, init } = templateWorkspace(t);
  const content = join(root, 'content');
  mkdirSync(content);
  init('--if-missing');
  assert.deepEqual(readdirSync(content), []);
  writeFileSync(join(content, 'keep'), 'keep');
  init('--if-missing');
  assert.deepEqual(readdirSync(content), ['keep']);
});

test('Node PEM, ES512 signatures in both directions, live checks against a local snapshot', async t => {
  const { root, code } = workspace(t);
  const content = join(root, '测试 content');
  const product = 'RokuRoku 测试 #1+%2F 🎮';
  const unit = join(content, 'products', product, 'base');
  mkdirSync(join(unit, 'versions', '1.0.0'), { recursive: true });
  const { publicKey, privateKey } = createKeys(join(root, 'custom-keys', product));
  writeFileSync(join(unit, 'package.toml'), 'schema_version=1\npackage="base"\ncurrent="1.0.0"\n');
  const data = Buffer.from([0, 13, 10, 255, 2]); // Digest contains both '+' and '/'.
  writeFileSync(join(unit, 'versions', '1.0.0', 'data.bin'), data);
  const git = (...args) => execFileSync('git', args, { cwd: content });
  git('init', '-b', 'main');
  git('add', 'products');
  git('-c', 'user.name=VTL tests', '-c', 'user.email=test@example.invalid', 'commit', '--no-gpg-sign', '-m', 'fixture');
  const tool = (cmd) => execFileSync(binary, [cmd], {
    cwd: code, env: { ...process.env, VTL_CONTENT_DIR: content, VTL_KEYS_DIR: join(root, 'custom-keys') }
  });
  tool('build');
  const path = join(code, 'dist', 'products', product, 'index.json');
  const jws = JSON.parse(readFileSync(path));
  const header = JSON.parse(Buffer.from(jws.protected, 'base64url'));
  assert.equal(header.alg, 'ES512');
  const input = Buffer.from(jws.protected + '.' + jws.payload);
  const sig = Buffer.from(jws.signature, 'base64url');
  assert.equal(sig.length, 132);
  assert.ok(verify('sha512', input, { key: publicKey, dsaEncoding: 'ieee-p1363' }, sig));
  jws.signature = sign('sha512', input, { key: privateKey, dsaEncoding: 'ieee-p1363' }).toString('base64url');
  writeFileSync(path, JSON.stringify(jws));
  tool('verify');
  const requests = [];
  const server = createServer((req, res) => {
    requests.push(req.url);
    const bytes = readFileSync(join(code, 'dist', decodeURIComponent(req.url)));
    res.setHeader('cache-control', req.url.endsWith('index.json') ? 'must-revalidate' : 'immutable');
    res.end(bytes);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => server.close());
  const cwd = process.cwd();
  try {
    process.chdir(code);
    await checkSite('http://127.0.0.1:' + server.address().port, { indexes: { [product]: jws }, hashes: {}, added: [] });
    const index = JSON.parse(Buffer.from(jws.payload, 'base64url'));
    assert.equal(index.product, product);
    const sha = index.packages[0].versions.stable[0].manifest_sha512;
    const manifest = readFileSync(join('dist', 'manifests', hashHex(sha) + '.json'));
    assert.equal(sha, createHash('sha512').update(manifest).digest('base64'));
    const expected = createHash('sha512').update(data).digest('base64');
    const file = JSON.parse(manifest).files[0];
    assert.equal(file.sha512, expected);
    assert.equal(file.chunks[0].sha512, expected);
    assert.ok(manifest.includes(expected));
    assert.deepEqual(requests, [
      '/products/RokuRoku%20%E6%B5%8B%E8%AF%95%20%231%2B%252F%20%F0%9F%8E%AE/index.json',
      '/manifests/' + hashHex(sha) + '.json',
      '/objects/' + createHash('sha512').update(data).digest('hex') + '.bin'
    ]);
  } finally {
    process.chdir(cwd);
  }
});
