import { readFileSync } from 'node:fs';
import { shell, text } from './pages.mjs';
const escape = (s) =>
  s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;');
const inline = (s) =>
  escape(s)
    .replace(/`([^`]+)`/g, '<code>$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/\[([^\]]+)\]\(([a-zA-Z0-9./#?=_-]+)\)/g, '<a href="$2">$1</a>');
const groups = [
  ['basics', '开始使用', 'Getting started'],
  ['bench', '工作台', 'Workbench'],
  ['automation', '自动化', 'Automation'],
  ['sdk', '开发扩展', 'Extensions'],
  ['modeling', '开发扩展', 'Extensions'],
  ['reference', '参考', 'Reference'],
];
// Pairs share an anchor and all executable snippets. Reject untranslated paragraphs.
export function manual(lang, write) {
  const t = text(lang),
    pages = [],
    index = [];
  const pair = (line) => {
    const bits = line.split(' || ');
    if (bits.length !== 2 || bits.some((x) => !x.trim())) throw Error('Missing translation: ' + line);
    return t(...bits);
  };
  for (const [group, zh, en] of groups) {
    const source = readFileSync(`website/manual/${group}.txt`, 'utf8');
    let page, section, fence;
    for (const line of source.split(/\r?\n/)) {
      if (fence) {
        if (line !== '```') {
          fence.lines.push(line);
          continue;
        }
        const code = fence.lines.join('\n');
        section.content += ' ' + code;
        page.html += `<div class="fragment"><div><span>${escape(fence.name)}</span><button class="copy" hidden>${t('复制', 'Copy')}</button></div><pre tabindex="0"><code>${escape(code)}</code></pre></div>`;
        fence = null;
        continue;
      }
      if (!line.trim()) continue;
      if (line.startsWith('```')) {
        fence = { name: line.slice(3), lines: [] };
        continue;
      }
      const sub = line.match(/^### (.*)$/);
      if (sub) {
        const title = pair(sub[1]);
        section.content += ' ' + title;
        page.html += `<h3>${escape(title)}</h3>`;
        continue;
      }
      const heading = line.match(/^(#{1,2}) ([\w-]+) (.*)$/);
      if (heading) {
        const [, kind, id, labels] = heading,
          title = pair(labels);
        if (kind === '#') {
          if (pages.some((p) => p.id === id)) throw Error('Duplicate chapter: ' + id);
          page = { id, title, group: t(zh, en), html: '', toc: [] };
          pages.push(page);
        } else {
          if (page.toc.some((s) => s.id === id)) throw Error('Duplicate heading: ' + id);
          page.toc.push({ title, id });
          page.html += `<h2 id="${id}"><a href="#${id}">${escape(title)}</a></h2>`;
        }
        section = {
          href: page.id + '.html' + (kind === '#' ? '' : '#' + id),
          title: kind === '#' ? title : page.title + ' / ' + title,
          content: '',
        };
        index.push(section);
        continue;
      }
      const item = line.match(/^(! |\- |\d+\. )?(.*)$/);
      const prefix = item[1],
        body = pair(item[2]);
      section.content += ' ' + body;
      if (!page.desc) page.desc = body.replace(/[`*]/g, '').replace(/\[([^\]]+)\]\([^)]*\)/g, '$1');
      if (!prefix) page.html += `<p>${inline(body)}</p>`;
      else if (prefix === '! ') page.html += `<p class="note">${inline(body)}</p>`;
      else
        page.html += `<p class="point"><span>${prefix === '- ' ? '•' : prefix.trim()}</span>${inline(body)}</p>`;
    }
    if (fence) throw Error('Unclosed code block in ' + group);
  }
  write(lang + '/search.json', JSON.stringify(index));
  for (const [i, p] of pages.entries()) {
    let nav = '';
    for (const [j, c] of pages.entries()) {
      if (c.group !== pages[j - 1]?.group) nav += `<strong>${c.group}</strong>`;
      nav += `<a href="${c.id}.html" ${i === j ? 'aria-current="page"' : ''}>${escape(c.title)}</a>`;
    }
    const prev = pages[i - 1],
      next = pages[i + 1];
    const toc = p.toc.map((s) => `<a href="#${s.id}">${escape(s.title)}</a>`).join('');
    const body = `<div class="manual"><aside><div class="lookup"><input type="search" id="search" placeholder="${t('查手册', 'Search manual')}" aria-label="${t('查手册', 'Search manual')}" aria-controls="results" autocomplete="off"><div id="results" hidden></div></div>
   <details id="chapters" open><summary>${t('查看目录', 'Chapters')}</summary><nav>${nav}</nav></details></aside>
   <article><div class="eyebrow">${t('使用手册', 'Manual')} / ${p.group}</div><h1>${escape(p.title)}</h1>${p.html}
   <nav class="turn">${prev ? `<a href="${prev.id}.html">← ${prev.title}</a>` : '<span></span>'}${next ? `<a href="${next.id}.html">${next.title} →</a>` : `<a href="./">${t('首页', 'Home')} →</a>`}</nav></article>
   <nav class="toc"><strong>${t('本页', 'On this page')}</strong>${toc}<a href="../lab/">${t('打开工作台', 'Open workbench')} ↗</a></nav></div>`;
    write(`${lang}/${p.id}.html`, shell(lang, p.id, p.title, escape(p.desc), body));
  }
  console.log(lang, pages.length, 'chapters,', index.length, 'search entries');
}
