import { generateKeyPairSync } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { checkInputDirectory } from './build-paths.mjs';

function generate() {
  const [arg, ...extra] = process.argv.slice(2);
  if (!arg?.trim() || extra.length) throw Error('Usage: node scripts/generate-keys.mjs <product-key-directory>');
  const dir = resolve(arg);
  checkInputDirectory(dir, 'Key directory', dirname(import.meta.dirname));
  const { publicKey, privateKey } = generateKeyPairSync('ec', {
    namedCurve: 'secp521r1',
    publicKeyEncoding: { type: 'spki', format: 'pem' },
    privateKeyEncoding: { type: 'pkcs8', format: 'pem' }
  });
  mkdirSync(dirname(dir), { recursive: true });
  mkdirSync(dir, { mode: 0o700 });
  writeFileSync(join(dir, 'private.pem'), privateKey, { mode: 0o600, flag: 'wx' });
  writeFileSync(join(dir, 'public.pem'), publicKey, { flag: 'wx' });
  console.log('Generated P-521 keys:', dir);
}

try {
  generate();
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
