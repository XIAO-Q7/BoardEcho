// Keep a version proposal reviewable: change only first-party package metadata.
import { readFileSync, writeFileSync } from 'node:fs';
export const workspaces = ['local-bridge', 'protocol', 'vscode-ext', 'web-app', 'workbench-ui'];
export function synchronize(version) {
  if (!/^\d+\.\d+\.\d+(-(alpha|beta|rc)\.[1-9]\d*)?$/.test(version)) throw Error('Invalid product version');
  const read = (f) => readFileSync(f, 'utf8');
  const json = (o) => JSON.stringify(o, null, 2) + '\n';
  const changes = new Map();
  const lock = JSON.parse(read('package-lock.json'));
  lock.version = version;
  for (const p of ['', ...workspaces.map((name) => 'packages/' + name)]) {
    const file = p ? p + '/package.json' : 'package.json';
    const pkg = JSON.parse(read(file));
    if (pkg.name !== lock.packages[p].name) throw Error('Unexpected workspace: ' + p);
    pkg.version = lock.packages[p].version = version;
    changes.set(file, json(pkg));
  }
  changes.set('package-lock.json', json(lock));
  let cargo = read('Cargo.lock');
  for (const name of ['boardecho-runtime', 'sim-probe']) {
    const file = `crates/${name}/Cargo.toml`;
    const toml = read(file);
    const old = toml.match(/^version = "([^"]+)"$/m)?.[0];
    const section = `name = "${name}"\n${old}`;
    if (!old || cargo.split(section).length !== 2) throw Error('Cargo lock mismatch: ' + name);
    const next = `version = "${version}"`;
    changes.set(file, toml.replace(old, next));
    cargo = cargo.replace(section, `name = "${name}"\n${next}`);
  }
  changes.set('Cargo.lock', cargo);
  for (const [file, content] of changes) if (read(file) !== content) writeFileSync(file, content);
}
