import { derived, writable } from 'svelte/store';
import { zh } from './messages';
import { version } from '../package.json';
export const productVersion = version;
export type Locale = 'zh' | 'en';
const key = 'boardecho.site.lang';
function initial(): Locale {
  try {
    const pref = localStorage.getItem(key);
    if (pref === 'zh' || pref === 'en') return pref;
  } catch {
    /* A webview may limit storage. */
  }
  return typeof navigator !== 'undefined' && navigator.language.startsWith('zh') ? 'zh' : 'en';
}
export const locale = writable<Locale>(initial());
export const translate = derived(
  locale,
  (lang) => (label: string) => (lang === 'zh' && Object.hasOwn(zh, label) ? zh[label] : label),
);
export function setLanguage(lang: Locale) {
  locale.set(lang);
  try {
    localStorage.setItem(key, lang);
  } catch {
    /* Retain in memory. */
  }
}
if (typeof document !== 'undefined')
  locale.subscribe((lang) => {
    document.documentElement.lang = lang === 'zh' ? 'zh-CN' : 'en';
    document.title = `BoardEcho ${version} · ${lang === 'zh' ? '仿真工作台' : 'Workbench'}`;
  });
