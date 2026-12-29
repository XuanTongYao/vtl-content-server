import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { checkSite } from './check.mjs';

const [operation, option, argument] = process.argv.slice(2);
const wrangler = resolve('node_modules/wrangler/bin/wrangler.js');
const run = (cmd, args, env = {}) => execFileSync(cmd, args, {
  stdio: 'inherit', env: { ...process.env, ...env }
});
const cargo = ['+stable', 'run', '--locked', '--release', '--'];
const tool = (...args) => run('cargo', [...cargo, ...args]);

function candidate() {
  return JSON.parse(execFileSync('cargo', [...cargo, 'candidate'], {
    encoding: 'utf8', maxBuffer: 128 * 1024 * 1024, stdio: ['ignore', 'pipe', 'inherit']
  }));
}

async function deploy() {
  if (process.argv.length !== 3 || process.env.npm_config_dry_run) {
    throw Error('Deployment does not accept flags. For a local preflight use npm run locals:dry-run or npx wrangler deploy --dry-run.');
  }
  tool('prepare');
  const record = candidate();
  const { id } = record;
  const output = resolve('.workspace', id + '.jsonl');
  writeFileSync(output, '');
  run(process.execPath, [wrangler, 'deploy', '--message', 'vtl-' + id], {
    WRANGLER_OUTPUT_FILE_PATH: output
  });
  const events = readFileSync(output, 'utf8').trim().split(/\r?\n/).filter(Boolean).map(s => JSON.parse(s));
  const result = events.findLast(e => e.type === 'deploy');
  if (!result?.version_id) throw Error('No confirmed deployment. Run npm run recover.');
  tool('confirm', id);
  console.log('Release recorded. Checking live version', result.version_id);
  const url = result.targets.find(s => s.startsWith('https://'));
  if (!url) throw Error('Release recorded, but no HTTPS target was returned for verification.');
  await checkSite(url, record);
}

async function recover() {
  if (option === '--discard') {
    // An unpublished candidate can be discarded even if another release took its number.
    if (!argument) throw Error('Expected the full pending deployment ID');
    tool('discard', argument);
    return;
  }
  const record = candidate();
  const { id } = record;
  console.log('Pending deployment: vtl-' + id);
  const history = execFileSync(process.execPath, [wrangler, 'deployments', 'list'], {
    encoding: 'utf8', stdio: ['inherit', 'pipe', 'inherit'], env: { ...process.env, NO_COLOR: '1' }
  });
  console.log(history);
  if (!option || !history.includes('vtl-' + id)) {
    throw Error('Check deployment history. To confirm, run npm run recover -- https://<worker>.<account>.workers.dev');
  }
  tool('verify');
  await checkSite(option, record);
  tool('confirm', id);
}

switch (operation) {
  case 'deploy': await deploy(); break;
  case 'recover': await recover(); break;
  default: throw Error('Expected deploy or recover');
}
