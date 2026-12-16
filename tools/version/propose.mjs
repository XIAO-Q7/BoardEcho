// Release Please operates on the checked-out Git history. No network, token, tag or publish here.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { synchronize } from './sync.mjs';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { GitHub } = require('release-please');
const { buildStrategy } = require('release-please/build/src/factory');
const { parseConventionalCommits } = require('release-please/build/src/commit');
const { TagName } = require('release-please/build/src/util/tag-name');
const git = (...args) => execFileSync('git', args, { encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 });
const files = ['version.txt', 'CHANGELOG.md'];
const read = (p) => readFileSync(p, 'utf8');
const write = process.argv[2] === '--write';
if (process.argv.length !== (write ? 3 : 2)) throw Error('Usage: node tools/version/propose.mjs [--write]');
if (git('rev-parse', '--is-shallow-repository').trim() !== 'false') throw Error('Fetch full history and tags first');
if (git('status', '--porcelain', '--', ...files)) throw Error('uncommitted version or changelog edits');
const current = read(files[0]).trim();
const format = /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-(?:alpha|beta|rc)\.[1-9]\d*)?$/;
if (!format.test(current)) throw Error('Invalid product version');
const latest = `v${current}`;
let previous;
if (current !== '0.0.0') {
  if (!git('tag', '--list', latest).trim()) {
    console.log(`Waiting for maintainer tag ${latest}; no new proposal`);
    process.exit(0);
  }
  const sha = git('rev-parse', `refs/tags/${latest}^{commit}`).trim();
  git('merge-base', '--is-ancestor', sha, 'HEAD');
  if (git('show', `${sha}:version.txt`).trim() !== current) throw Error('Tag/version mismatch');
  previous = { sha, tag: TagName.parse(latest) };
}
const log = git('log', '--no-merges', '-z', '--format=%H%x00%B', previous ? `${previous.sha}..HEAD` : 'HEAD');
const fields = log.split('\0');
const commits = [];
for (let i = 0; i + 1 < fields.length; i += 2) commits.push({ sha: fields[i], message: fields[i + 1], files: [] });
const github = await GitHub.create({ owner: 'XIAO-Q7', repo: 'BoardEcho', defaultBranch: 'main' });
const strategy = await buildStrategy({
  github, releaseType: 'simple', targetBranch: 'main', includeComponentInTag: false,
  initialVersion: '0.1.0-beta.1', versioning: 'prerelease', prerelease: true, prereleaseType: 'beta',
  bumpMinorPreMajor: true, skipGithubRelease: true,
  changelogSections: [
    ['feat', '新功能'], ['fix', '问题修复'], ['perf', '性能优化'], ['refactor', '重构'],
    ['docs', '文档'], ['revert', '回退'], ['test', '测试', true], ['ci', '持续集成', true], ['chore', '维护', true],
  ].map(([type, section, hidden = false]) => ({ type, section, hidden })),
});
const proposal = await strategy.buildReleasePullRequest(parseConventionalCommits(commits), previous);
if (!proposal) {
  console.log('No user-facing changes');
  process.exit(0);
}
const changes = new Map(proposal.updates.map(({ path, updater }) => {
  if (!files.includes(path)) throw Error(`Unexpected version output: ${path}`);
  // The first release owns the header; don't duplicate the bootstrap heading.
  return [path, updater.updateContent(!previous && path === 'CHANGELOG.md' ? '' : read(path))];
}));
if (changes.size !== files.length) throw Error('Incomplete release proposal');
const next = changes.get('version.txt').trim();
if (!format.test(next) || TagName.parse(`v${next}`).version.compare(TagName.parse(latest).version) <= 0)
  throw Error('Release proposal must advance the product version');
const guide = read('CHANGELOG.md').split('<!-- first-release -->')[1]?.trim();
if (!previous && guide) {
  const generated = changes.get('CHANGELOG.md');
  if (!/^## .+$/m.test(generated)) throw Error('Missing proposal heading');
  changes.set('CHANGELOG.md', generated.replace(/^## .+$/m, (h) => `${h}\n\n${guide}`));
}
if (write && existsSync('Cargo.lock')) {
  if (git('status', '--porcelain', '--', 'Cargo.lock', 'package*.json', 'packages/*/package.json', 'crates/*/Cargo.toml'))
    throw Error('Uncommitted package edits');
  synchronize(next);
}
console.log(proposal.title.toString());
console.log(changes.get('CHANGELOG.md'));
if (write) for (const [path, content] of changes) writeFileSync(path, content);
