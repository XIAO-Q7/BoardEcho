"""Release policy, using only local files and no GitHub credentials."""
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
import release


class ReleaseTests(unittest.TestCase):
    def test_remote_release_trigger(self):
        workflows = release.ROOT / '.github/workflows'
        # Keep the complete event block explicit. GitHub globs use + for one or more.
        spec = (workflows / 'verify.yml').read_text('utf8')
        events = spec.split('\non:\n', 1)[1].split('\npermissions:', 1)[0]
        self.assertEqual(events, "  push:\n    tags: ['v[0-9]+.[0-9]+.[0-9]+']")
        self.assertFalse((workflows / 'version.yml').exists())
        self.assertNotIn('workflow_dispatch', spec)
        self.assertNotIn('pull_request', spec)
        self.assertIn('github.event.created && !github.event.deleted && !github.event.forced', spec)
        self.assertIn('finish --all --tag', spec)
        self.assertIn('--draft --verify-tag', spec)

    def test_product_licences(self):
        import json
        root = release.ROOT
        self.assertEqual((root / 'LICENSE').read_bytes(), (root / 'LICENSE.engine').read_bytes())
        self.assertIn('Attribution 4.0 International', (root / 'LICENSE-DOCS.txt').read_text('utf8'))
        terms = (root / 'LICENSING.md').read_text('utf8')
        for marker in ['Apache-2.0', 'CC BY 4.0', 'third-party', 'trademarks']:
            self.assertIn(marker, terms)
        lock = json.loads((root / 'package-lock.json').read_bytes())['packages']
        for path in [root, *(root / 'packages').glob('*')]:
            if (path / 'package.json').is_file():
                key = '' if path == root else path.relative_to(root).as_posix()
                self.assertEqual(json.loads((path / 'package.json').read_bytes())['license'], 'Apache-2.0')
                self.assertEqual(lock[key]['license'], 'Apache-2.0')

    def test_native_notice_coverage(self):
        import io
        output = io.StringIO()
        release.write_native_licence(output, 'wasmi', '2.0.6', 'MIT/Apache-2.0', [])
        self.assertIn('Apache License', output.getvalue())
        output = io.StringIO()
        release.write_native_licence(output, 'cranelift-bitset', '0.129.2', 'Apache-2.0 WITH LLVM-exception', [])
        self.assertIn('LLVM Exceptions', output.getvalue())
        with self.assertRaises(ValueError):
            release.write_native_licence(io.StringIO(), 'unknown', '1.0.0', 'MIT', [])

    def test_only_current_tag_and_its_own_section(self):
        log = '# Changelog\n\n## [0.1.0-beta.2](https://example.org) (2026-12-16)\n\n### Fix\n\n* correct clock\n\n## 0.1.0-beta.1 (2026-12-01)\n\n* old\n'
        text = release.notes('v0.1.0-beta.2', '0.1.0-beta.2', log)
        self.assertIn('correct clock', text)
        self.assertNotIn('* old', text)
        self.assertIn('first', release.notes('v1.0.0', '1.0.0', '## 1.0.0 (2026-12-01)\n* first'))
        for tag in ['v0.1.0-beta.1', '0.1.0-beta.2', 'v1.2', 'v0.0.0', 'v0.1.0-beta.2/other', 'v0.1.0-beta.2\n', 'v01.0.0']:
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release.notes(tag, '0.1.0-beta.2', log)
        with self.assertRaises(ValueError):
            release.notes('v0.1.0-beta.1', '0.1.0-beta.1', log)
        with self.assertRaises(ValueError):
            release.notes('v0.1.0-beta.2', '0.1.0-beta.2', '## 0.1.0-beta.2\n')

    def test_checksums_and_exact_membership(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            f = root / 'demo.zip'
            f.write_bytes(b'contents')
            release.seal(root, {'demo.zip'})
            release.check(root, {'demo.zip'})
            f.write_bytes(b'changed')
            with self.assertRaises(ValueError):
                release.check(root, {'demo.zip'})
            with self.assertRaises(ValueError):
                release.seal(root, {'demo.zip', 'missing.zip'})
            (root / 'unexpected.txt').touch()
            with self.assertRaises(ValueError):
                release.seal(root, {'demo.zip'})

    def test_unsupported_platform_or_architecture(self):
        self.assertEqual(release.platform_id('darwin', 'arm64'), 'macOS-arm64')
        self.assertEqual(release.platform_id('win32', 'AMD64'), 'Windows-x64')
        self.assertEqual(release.platform_id('linux', 'aarch64'), 'Linux-arm64')
        self.assertEqual(release.platform_id('linux', 'x86_64'), 'Linux-x64')
        with self.assertRaises(ValueError):
            release.platform_id('darwin', 'x86_64')


if __name__ == '__main__':
    unittest.main()
