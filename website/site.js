const lang = document.documentElement.lang.slice(0, 2);
try {
  localStorage.setItem('boardecho.site.lang', lang);
} catch {
  /* Explicit language links still work. */
}
const other = document.querySelector('#language');
function syncAnchor() {
  other.hash = location.hash;
}
syncAnchor();
window.addEventListener('hashchange', syncAnchor);
const filter = document.querySelector('#catalog-filter');
if (filter) {
  const count = document.querySelector('#catalog-count');
  const rows = Array.from(document.querySelectorAll('.catalog tbody tr'), (row) => ({
    row,
    terms: [row.closest('table').caption.textContent, row.textContent, row.querySelector('code')?.title]
      .join(' ')
      .toLowerCase(),
  }));
  function applyFilter() {
    const words = filter.value.trim().toLowerCase().split(/\s+/);
    let shown = 0;
    for (const { row, terms } of rows) {
      row.hidden = !words.every((word) => terms.includes(word));
      if (!row.hidden) shown++;
    }
    count.textContent = `${shown} / ${rows.length}`;
    for (const box of document.querySelectorAll('.table-scroll'))
      box.hidden = !box.querySelector('tbody tr:not([hidden])');
  }
  filter.addEventListener('input', applyFilter);
  document.querySelector('#catalog-clear').onclick = () => {
    filter.value = '';
    applyFilter();
    filter.focus();
  };
  applyFilter();
}
const copyQQ = document.querySelector('#copy-qq');
if (copyQQ && navigator.clipboard) {
  copyQQ.hidden = false;
  copyQQ.onclick = async () => {
    const status = document.querySelector('#copy-status');
    const number = document.querySelector('.group-id strong').textContent;
    try {
      await navigator.clipboard.writeText(number);
      status.textContent = lang === 'zh' ? '已复制' : 'Copied';
    } catch {
      status.textContent = lang === 'zh' ? '请选择群号手动复制' : 'Select the number to copy it';
    }
  };
}
const field = document.querySelector('#search');
if (field) {
  const chapters = document.querySelector('#chapters');
  const narrow = matchMedia('(max-width:800px)');
  function adjust() {
    chapters.open = !narrow.matches;
  }
  adjust();
  narrow.addEventListener('change', adjust);
  const results = document.querySelector('#results');
  const cn = lang === 'zh';
  let index,
    revision = 0;
  function close() {
    revision++;
    results.hidden = true;
    results.replaceChildren();
  }
  async function search() {
    const q = field.value.trim().toLowerCase();
    close();
    if (!q) return;
    const current = revision;
    try {
      index ??= fetch('./search.json').then((r) => {
        if (!r.ok) throw Error(r.status);
        return r.json();
      });
      const sections = await index;
      if (current !== revision || document.activeElement !== field) return;
      const words = q.split(/\s+/);
      const matches = sections.filter((s) =>
        words.every((w) => (s.title + s.content).toLowerCase().includes(w)),
      );
      const rank = (s) => (s.title.toLowerCase().includes(q) ? 0 : 1);
      for (const s of matches.sort((a, b) => rank(a) - rank(b))) {
        const a = document.createElement('a');
        a.textContent = s.title;
        a.href = s.href;
        results.append(a);
      }
      if (!matches.length)
        results.textContent = cn ? '没有找到。试试引脚名或型号。' : 'No matches. Try a pin or chip name.';
    } catch {
      index = null;
      if (current !== revision) return;
      results.textContent = cn ? '索引未载入，请用目录。' : 'Search unavailable. Use the chapter list.';
    }
    results.hidden = false;
  }
  field.oninput = field.onfocus = search;
  field.onkeydown = (e) => {
    if (e.key === 'Enter') results.querySelector('a')?.click();
    if (e.key === 'ArrowDown') results.querySelector('a')?.focus();
  };
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && !results.hidden) {
      field.focus();
      close();
    }
  });
  document.addEventListener('click', (e) => {
    if (e.target !== field) close();
  });
  document.addEventListener('focusin', (e) => {
    if (!e.target.closest('.lookup')) close();
  });
  for (const btn of document.querySelectorAll('.copy')) {
    if (!navigator.clipboard) continue;
    btn.hidden = false;
    const label = btn.textContent;
    btn.onclick = async () => {
      const code = btn.parentElement.nextElementSibling.textContent;
      try {
        await navigator.clipboard.writeText(code);
        btn.textContent = cn ? '已复制' : 'Copied';
      } catch {
        btn.textContent = cn ? '请手动复制' : 'Select text instead';
      }
      setTimeout(() => (btn.textContent = label), 1700);
    };
  }
  for (const link of document.querySelectorAll('article a[href^="../kit/"],article a[href$=".elf"]'))
    link.download = '';
}
