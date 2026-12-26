import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
const read = (p) => readFileSync(p, 'utf8');
const product = JSON.parse(read('package.json')).version;
const declared = read('version.txt').trim();
assert.equal(product, declared);
assert.notEqual(product, '0.0.0');
const lock = JSON.parse(read('package-lock.json'));
assert.equal(lock.version, product);
for (const name of ['', 'local-bridge', 'protocol', 'workbench-ui', 'web-app', 'vscode-ext']) {
  const path = name ? 'packages/' + name : '';
  assert.equal(JSON.parse(read((path ? path + '/' : '') + 'package.json')).version, product, path);
  assert.equal(lock.packages[path].version, product, path);
}
const { packages } = JSON.parse(
  execFileSync('cargo', ['metadata', '--locked', '--offline', '--no-deps', '--format-version', '1'], {
    encoding: 'utf8',
  }),
);
for (const crate of packages) assert.equal(crate.version, product, crate.name);
assert.ok(read('CHANGELOG.md').includes(product));
console.log('Product', product, 'across npm, cargo and release notes');
