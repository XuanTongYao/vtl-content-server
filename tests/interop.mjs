import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { generateKeyPairSync, createHash, sign, verify } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { join, resolve } from 'node:path';
import { checkSite } from '../scripts/check.mjs';

test('Node PEM, ES512 signatures in both directions, live checks against a local snapshot', async t => {
  const target = resolve(process.env.CARGO_TARGET_DIR || 'target');
  const root = mkdtempSync(join(target, 'tmp', 'interop-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const code = join(root, 'code');
  const content = join(root, 'content');
  const product = 'RokuRoku 测试 #1+%2F 🎮';
  const unit = join(content, 'products', product, 'base');
  mkdirSync(code);
  mkdirSync(join(unit, 'versions', '1.0.0'), { recursive: true });
  const keys = join(root, 'custom-keys', product);
  mkdirSync(keys, { recursive: true });
  const { publicKey, privateKey } = generateKeyPairSync('ec', {
    namedCurve: 'secp521r1',
    publicKeyEncoding: { type: 'spki', format: 'pem' },
    privateKeyEncoding: { type: 'pkcs8', format: 'pem' }
  });
  writeFileSync(join(keys, 'private.pem'), privateKey, { mode: 0o600, flag: 'wx' });
  writeFileSync(join(keys, 'public.pem'), publicKey, { flag: 'wx' });
  writeFileSync(join(unit, 'package.toml'), 'schema_version=1\npackage="base"\ncurrent="1.0.0"\n');
  const data = Buffer.from([0, 13, 10, 255]);
  writeFileSync(join(unit, 'versions', '1.0.0', 'data.bin'), data);
  const git = (...args) => execFileSync('git', args, { cwd: content });
  git('init', '-b', 'main');
  git('add', 'products');
  git('-c', 'user.name=VTL tests', '-c', 'user.email=test@example.invalid', 'commit', '--no-gpg-sign', '-m', 'fixture');
  const tool = (cmd) => execFileSync(join(target, 'debug', 'vtl-content' + (process.platform === 'win32' ? '.exe' : '')), [cmd], {
    cwd: code, env: { ...process.env, VTL_KEYS_DIR: join(root, 'custom-keys') }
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
    await checkSite('http://127.0.0.1:' + server.address().port, { indexes: { [product]: jws } }, {});
    const index = JSON.parse(Buffer.from(jws.payload, 'base64url'));
    assert.equal(index.product, product);
    assert.deepEqual(requests, [
      '/products/RokuRoku%20%E6%B5%8B%E8%AF%95%20%231%2B%252F%20%F0%9F%8E%AE/index.json',
      '/manifests/' + index.packages[0].versions.stable[0].manifest_sha512 + '.json',
      '/objects/' + createHash('sha512').update(data).digest('hex') + '.bin'
    ]);
  } finally {
    process.chdir(cwd);
  }
});
