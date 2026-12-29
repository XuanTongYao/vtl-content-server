import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { setTimeout as wait } from 'node:timers/promises';

const digest = data => createHash('sha512').update(data).digest('hex');
const hashHex = value => Buffer.from(value, 'base64').toString('hex');

async function fetchChecked(base, path, sha, immutable) {
  for (let attempt = 0; ; attempt++) {
    try {
      const response = await fetch(new URL('/' + path, base), {
        redirect: 'error', signal: AbortSignal.timeout(30000), cache: 'no-cache'
      });
      if (!response.ok) throw Error(path + ' HTTP ' + response.status);
      const data = Buffer.from(await response.arrayBuffer());
      if (digest(data) !== sha) throw Error(path + ' SHA-512 mismatch');
      const cache = response.headers.get('cache-control') ?? '';
      if (!cache.includes(immutable ? 'immutable' : 'must-revalidate')) {
        throw Error(path + ' cache-control: ' + cache);
      }
      return data;
    } catch (error) {
      if (attempt === 4) throw error;
      await wait(1000 * 2 ** attempt);
    }
  }
}

// Compare exact bytes with the candidate verified by Rust, then prefer previously unseen objects.
export async function checkSite(url, record) {
  const base = new URL(url);
  if (base.protocol !== 'https:' && !['localhost', '127.0.0.1'].includes(base.hostname)) {
    throw Error('Use HTTPS for remote verification');
  }
  const newChunks = new Set(record.added);
  const sampled = new Set();
  for (const [product, jws] of Object.entries(record.indexes)) {
    const path = 'products/' + encodeURIComponent(product) + '/index.json';
    const raw = readFileSync('dist/products/' + product + '/index.json');
    const signed = JSON.parse(raw);
    if (['protected', 'payload', 'signature'].some(k => signed[k] !== jws[k])) {
      throw Error(path + ' differs from the pending release');
    }
    await fetchChecked(base, path, digest(raw), false);
    const index = JSON.parse(Buffer.from(jws.payload, 'base64url'));
    for (const pkg of index.packages) {
      const versions = [...pkg.versions.stable, ...pkg.versions.unstable];
      const prefix = [product, pkg.package, pkg.platform, ''].join('/');
      const added = versions.filter(v => v.version === 'persistent' || Object.hasOwn(record.hashes, prefix + v.version));
      const sample = added.length ? added : [versions.find(v => v.version === pkg.current)];
      for (const release of sample) {
        const sha = hashHex(release.manifest_sha512);
        const manifest = JSON.parse(await fetchChecked(base, `manifests/${sha}.json`, sha, true));
        const chunks = manifest.files.flatMap(file => file.chunks);
        const chunk = chunks.find(c => !sampled.has(c.sha512) && newChunks.has(hashHex(c.sha512))) ?? chunks[0];
        if (chunk && !sampled.has(chunk.sha512)) {
          const hex = hashHex(chunk.sha512);
          await fetchChecked(base, `objects/${hex}.bin`, hex, true);
          sampled.add(chunk.sha512);
        }
      }
    }
    console.log('Verified live product:', product);
  }
}
