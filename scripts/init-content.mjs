import { execFileSync } from 'node:child_process';
import {
  cpSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, renameSync, rmSync
} from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { checkInputDirectory } from './build-paths.mjs';

function createRepository(dir) {
  const template = resolve(import.meta.dirname, '../content_template');
  const files = ['.gitattributes', '.gitignore', 'README.md', 'locals'];
  for (const file of files) {
    cpSync(join(template, file), join(dir, file), {
      recursive: true, filter: path => basename(path).toLowerCase() !== '.git'
    });
  }
  mkdirSync(join(dir, 'products'));

  // A caller such as a Git hook may have selected another worktree or index.
  const env = { ...process.env };
  for (const key of ['GIT_DIR', 'GIT_COMMON_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE',
    'GIT_OBJECT_DIRECTORY', 'GIT_ALTERNATE_OBJECT_DIRECTORIES', 'GIT_NAMESPACE']) {
    delete env[key];
  }
  execFileSync('git', ['init', '-q', '-b', 'main'], { cwd: dir, env, stdio: 'inherit' });
}

function init() {
  const [arg, ...extra] = process.argv.slice(2);
  const automatic = arg === '--if-missing';
  if (extra.length || arg === '' || (!automatic && arg?.startsWith('--'))) {
    throw Error('Usage: npm run init:content -- [directory]');
  }
  const configured = process.env.VTL_CONTENT_DIR;
  const requested = automatic ? undefined : arg;
  const dir = resolve(requested || configured || '../content');
  const existing = lstatSync(dir, { throwIfNoEntry: false });
  if (automatic && (configured || existing)) return;
  if (existing && (!existing.isDirectory() || readdirSync(dir).length)) {
    throw Error('Content repository requires a new or empty directory: ' + dir);
  }

  checkInputDirectory(dir, 'Content repository');

  // Finish initialization before making any template files visible at the destination.
  if (!existing) mkdirSync(dirname(dir), { recursive: true });
  const stage = mkdtempSync(join(existing ? dir : dirname(dir), '.vtl-init-'));
  try {
    createRepository(stage);
    if (existing) {
      if (readdirSync(dir).length !== 1) throw Error('Content directory changed: ' + dir);
      for (const file of readdirSync(stage)) renameSync(join(stage, file), join(dir, file));
    } else {
      renameSync(stage, dir);
    }
  } finally {
    rmSync(stage, { recursive: true, force: true, maxRetries: 3 });
  }
  console.log('Initialized content repository:', dir);
}

try {
  init();
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
