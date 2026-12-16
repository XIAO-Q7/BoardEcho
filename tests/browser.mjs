import { chromium } from 'playwright-core';
import { existsSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { homedir } from 'node:os';
export function launchBrowser() {
  const cache = process.env.PLAYWRIGHT_BROWSERS_PATH ?? join(homedir(), '.cache/ms-playwright');
  const local = existsSync(cache)
    ? readdirSync(cache)
        .filter((s) => s.startsWith('chromium_headless_shell-'))
        .sort((a, b) => a.localeCompare(b, undefined, { numeric: true }))
        .at(-1)
    : null;
  const executablePath =
    process.env.CHROMIUM_PATH ??
    (local ? join(cache, local, 'chrome-headless-shell-linux64/chrome-headless-shell') : undefined);
  return chromium.launch({ executablePath, headless: true, args: ['--no-sandbox'] });
}
