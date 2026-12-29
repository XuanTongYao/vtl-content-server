import { existsSync, realpathSync } from 'node:fs';
import { dirname, isAbsolute, relative, resolve, sep } from 'node:path';

// Resolve directory links even when the last components do not exist yet.
function physicalPath(path) {
  let parent = path;
  while (!existsSync(parent) && dirname(parent) !== parent) parent = dirname(parent);
  return resolve(realpathSync.native(parent), relative(parent, path));
}

export function checkInputDirectory(dir, label, code = process.cwd()) {
  const target = physicalPath(dir);
  for (const name of ['.workspace', 'dist']) {
    const path = relative(physicalPath(resolve(code, name)), target);
    if (!isAbsolute(path) && path.split(sep)[0] !== '..') {
      throw Error(label + ' must be outside build directories: ' + dir);
    }
  }
}
