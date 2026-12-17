const el = (id) => document.getElementById(id);
const bench = el('bench'),
  key = el('b1');
const zh = document.documentElement.lang.startsWith('zh');
const inputSources = new Set();
let worker, timeout, sample, pulse;
function status(state, cn, en) {
  bench.dataset.state = state;
  key.disabled = state !== 'ready';
  el('hint').textContent = zh ? cn : en;
}
function resetPanel() {
  clearTimeout(pulse);
  clearTimeout(timeout);
  worker?.terminate();
  worker = null;
  inputSources.clear();
  for (const id of ['pc', 'pb', 'uart']) el(id).textContent = '–';
  delete bench.dataset.lit;
  delete bench.dataset.down;
  delete bench.dataset.position;
  el('led').textContent = '–';
}
function fail(error) {
  console.warn('BoardEcho', error);
  resetPanel();
  status(
    'error',
    '仿真未启动。请用 HTTP(S) 打开，检查网络后重试。',
    'Could not start. Use HTTP(S), check the connection and retry.',
  );
}
function start(id) {
  resetPanel();
  sample = id;
  const drive = id === 'drive';
  el('language').search = drive ? '' : '?demo=noop';
  const elf = drive ? 'f429-button-led-uart' : 'f429-noop';
  for (const name of ['drive', 'noop']) el(name).setAttribute('aria-pressed', String(name === id));
  el('open-lab').href = `../lab/?demo=${elf}`;
  status('loading', '正在载入固件…', 'Loading firmware…');
  try {
    const current = new Worker(new URL('firmware.js', import.meta.url), { type: 'module' });
    worker = current;
    current.onerror = (e) => {
      if (worker === current) fail(e.message);
    };
    current.onmessage = ({ data }) => {
      if (worker !== current) return;
      clearTimeout(timeout);
      if (data.error) return fail(data.error);
      const pin = (level) => ({ high: '1', low: '0', floating: 'Z', conflict: 'X' })[level] ?? '?';
      el('pc').textContent = pin(data.levels[0]);
      el('pb').textContent = pin(data.levels[1]);
      el('uart').textContent = data.tx || '–';
      bench.dataset.down = data.down;
      bench.dataset.lit = data.lit;
      bench.dataset.position = data.position;
      el('led').textContent = data.lit ? 'ON' : 'OFF';
      if (drive)
        status(
          'ready',
          '按住橙色按钮 B1 或键盘 B 键，观察 PB0 和绿灯 LD1。',
          'Hold the orange B1 button or the B key and watch PB0 and LD1.',
        );
      else
        status(
          'ready',
          '再按 B1：空循环不驱动 PB0，所以显示 Z（高阻悬空），灯不会亮。',
          'Press B1 again: the empty loop never drives PB0, so it stays Z (floating) and LD1 stays off.',
        );
    };
    timeout = setTimeout(() => fail('Timeout'), 30000);
    current.postMessage({ sample: elf });
  } catch (e) {
    fail(e);
  }
}
function setInput(source, down) {
  if (key.disabled) return;
  const before = inputSources.size > 0;
  if (down) inputSources.add(source);
  else inputSources.delete(source);
  if (before !== Boolean(inputSources.size)) worker.postMessage({ down: !before });
}
function releaseAll() {
  for (const source of inputSources) setInput(source, false);
}
key.onpointerdown = (e) => {
  if (e.button !== 0 || key.disabled) return;
  key.setPointerCapture(e.pointerId);
  setInput(e.pointerId, true);
};
key.onlostpointercapture = key.onpointerup = key.onpointercancel = (e) => setInput(e.pointerId, false);
key.oncontextmenu = (e) => e.preventDefault();
// Assistive technology can activate a button without any pointer/key events.
key.onclick = (e) => {
  if (e.detail !== 0 || inputSources.size) return;
  setInput('click', true);
  pulse = setTimeout(() => setInput('click', false), 350);
};
window.addEventListener('keydown', (e) => {
  if (e.metaKey || e.altKey || e.ctrlKey || e.isComposing) return;
  if (e.code === 'KeyB' || (e.target === key && ['Space', 'Enter'].includes(e.code))) {
    e.preventDefault();
    if (!e.repeat) setInput(e.code, true);
  }
});
window.addEventListener('keyup', (e) => setInput(e.code, false));
window.addEventListener('blur', releaseAll);
document.addEventListener('visibilitychange', () => {
  if (document.hidden) releaseAll();
});
window.addEventListener('pagehide', resetPanel);
window.addEventListener('pageshow', (e) => {
  if (e.persisted) start(sample);
});
for (const id of ['drive', 'noop']) el(id).onclick = () => start(id);
el('retry').onclick = () => start(sample);
start(new URLSearchParams(location.search).get('demo') === 'noop' ? 'noop' : 'drive');
