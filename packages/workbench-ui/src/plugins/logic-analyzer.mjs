// Standalone ES module. No Svelte dependency, private workbench imports or wall-clock sampling.
/** @typedef {import('@boardecho/protocol').SignalEvent} Sample */
/** @typedef {import('@boardecho/protocol').PinMeta} Pin */
/** @typedef {import('@boardecho/protocol').SignalOptions} Options */
const LIMIT = 65536;
const colors = ['#bcf69e', '#68ccff', '#ffca85', '#daaeff', '#73e2ce', '#f599ac'];
/** @param {number} t */
function duration(t) {
  return t === 0
    ? '0 s'
    : t < 1e-6
      ? `${+(t * 1e9).toPrecision(5)} ns`
      : t < 1e-3
        ? `${+(t * 1e6).toPrecision(5)} µs`
        : t < 1
          ? `${+(t * 1e3).toPrecision(5)} ms`
          : `${+t.toPrecision(6)} s`;
}
/** @param {string} name @param {string} text */
function download(name, text) {
  const url = URL.createObjectURL(new Blob([text], { type: 'text/plain;charset=utf-8' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
/** @param {Sample[]} data @param {Pin[]} pins @param {number} origin @param {number} end @param {string} note */
function vcd(data, pins, origin, end, note) {
  const lines = [
    '$version BoardEcho Logic Analyzer $end',
    '$timescale 1ps $end',
    `$comment t0=${origin} s; ${note} $end`,
    '$scope module pins $end',
  ];
  const codes = new Map(pins.map((p, i) => [p.id, String.fromCharCode(33 + i)]));
  for (const p of pins)
    lines.push(`$var wire 1 ${codes.get(p.id)} ${p.label.replace(/[^0-9a-z_]/gi, '_')} $end`);
  lines.push('$upscope $end', '$enddefinitions $end', '#0', '$dumpvars');
  let t = 0;
  for (const [i, e] of data.entries()) {
    if (i === pins.length) lines.push('$end');
    if (e.kind !== 'pin') continue;
    const at = Math.round((e.seconds - origin) * 1e12);
    if (at !== t) {
      lines.push('#' + at);
      t = at;
    }
    const value = { low: '0', high: '1', floating: 'z', conflict: 'x' }[e.value];
    lines.push(`${value}${codes.get(e.channel)}`);
  }
  if (data.length === pins.length) lines.push('$end');
  const final = Math.round((end - origin) * 1e12);
  if (final > t) lines.push('#' + final);
  return lines.join('\n') + '\n';
}
/** @type {import('@boardecho/protocol').ToolPlugin} */
const analyzer = {
  id: 'twinbench.logic',
  title: 'Logic Analyzer',
  sdk: 1,
  version: '1.0.0',
  activate(plugin) {
    plugin.panel({
      id: 'logic',
      slot: 'dock',
      title: 'Logic Analyzer',
      order: 35,
      keepAlive: true,
      mount(root, ctx) {
        // This panel can stay mounted while recording. Relabel controls in place.
        const chinese = () => document.documentElement.lang.startsWith('zh');
        /** @type {Record<string,string>} */
        const labels = {
          'Add pin': '添加引脚',
          'Start capture': '开始采集',
          'Stop capture': '停止采集',
          'Clear capture': '清空采集',
          'Export CSV': '导出 CSV',
          'Export VCD': '导出 VCD',
          'Fit capture': '完整波形',
          'Zoom in': '放大',
          'Zoom out': '缩小',
          Ready: '就绪',
          Capturing: '采集中',
          'Arming…': '准备中…',
          Digital: '数字信号',
          stopped: '已停止',
          'Select a pin or UART': '请先选择引脚或串口',
          'Add CLK, DATA and CS in order': '依次添加 CLK、DATA、CS',
          'Add SCL and SDA in order': '依次添加 SCL、SDA',
          'Load firmware and release debugger control first': '请先加载固件并断开调试器',
          'Analyzer pin': '分析仪引脚',
          'Logic decoder': '解码方式',
          'SPI mode': 'SPI 模式',
          'Pan waveform': '平移波形',
          'Digital signals in virtual time': '仿真时间内的数字信号',
        };
        /** @param {string} text */
        const tr = (text) => (chinese() && Object.hasOwn(labels, text) ? labels[text] : text);
        let phase = 'Ready';
        const meta = ctx.view().meta;
        /** @type {Pin[]} */ const pins = [];
        /** @type {Sample[]} */ const data = [];
        /** @type {import('@boardecho/protocol').SignalStop|undefined} */ let stop;
        let active = false,
          origin = 0,
          end = 0,
          generation = 0,
          truncated = 0,
          frame = 0,
          zoom = 1,
          center = 0.5;
        /** @type {number[]} */ let cursors = [];
        const bar = document.createElement('div'),
          channels = document.createElement('div'),
          nav = document.createElement('div');
        for (const r of [bar, channels, nav]) r.className = 'dock-line';
        const status = document.createElement('strong'),
          readout = document.createElement('small'),
          detail = document.createElement('small');
        const waveform = document.createElement('canvas');
        waveform.style.cssText = 'display:block;width:100%;cursor:crosshair';
        waveform.setAttribute('aria-label', 'Digital signals in virtual time');
        const log = document.createElement('pre');
        log.style.cssText =
          'margin:4px 0;max-height:96px;overflow:auto;font:12px/16px monospace;color:#a2d7fc';
        const picker = document.createElement('select');
        picker.setAttribute('aria-label', 'Analyzer pin');
        for (const p of meta.pins) picker.add(new Option(p.label, p.id));
        const protocol = document.createElement('select');
        protocol.setAttribute('aria-label', 'Logic decoder');
        for (const [key, label] of [
          ['off', 'Digital'],
          ['spi', 'SPI · CLK, DATA, CS'],
          ['i2c', 'I²C · SCL, SDA'],
        ])
          protocol.add(new Option(label, key));
        const mode = document.createElement('select');
        mode.setAttribute('aria-label', 'SPI mode');
        for (let i = 0; i < 4; i++) mode.add(new Option('Mode ' + i, String(i)));
        const uart = document.createElement('input');
        uart.type = 'checkbox';
        uart.checked = true;
        const uartLabel = document.createElement('label');
        uartLabel.append(uart, meta.family === 'esp32s3' ? ' UART TX edges' : ' UART bytes');
        /** @param {string} title @param {()=>void} run */
        function button(title, run) {
          const b = document.createElement('button');
          b.textContent = tr(title);
          if (Object.hasOwn(labels, title)) b.dataset.caption = title;
          b.type = 'button';
          b.onclick = run;
          return b;
        }
        const add = button('Add pin', () => {
          const p = meta.pins.find((p) => p.id === picker.value);
          if (p) addPin(p);
        });
        const arm = button('Start capture', () => void start());
        const halt = button('Stop capture', () => {
          halt.disabled = true;
          void stop?.().catch(ctx.error);
        });
        const reset = button('Clear capture', () => {
          clear();
          update('Ready');
        });
        const basename = () => `${meta.id}-g${generation}-logic`;
        const csv = button('Export CSV', () => {
          const list = ['generation,position,seconds,kind,channel,value,flags,dropped'];
          for (const e of data)
            list.push([generation, e.position, e.seconds, e.kind, e.channel, e.value, e.flags, 0].join(','));
          if (truncated) list.push(`${generation},,${end},gap,,,,${truncated}`);
          download(basename() + '.csv', list.join('\n') + '\n');
        });
        const dump = button('Export VCD', () =>
          download(
            basename() + '.vcd',
            vcd(
              data,
              pins,
              origin,
              end,
              truncated ? `incomplete; ${truncated} events omitted` : 'digital pins',
            ),
          ),
        );
        const fit = button('Fit capture', () => {
          zoom = 1;
          center = 0.5;
          paint();
        });
        const plus = button('Zoom in', () => {
          zoom = Math.min(zoom * 2, 2 ** 32);
          if (cursors.length) center = (cursors[cursors.length - 1] - origin) / (end - origin || 1);
          paint();
        });
        const minus = button('Zoom out', () => {
          zoom = Math.max(1, zoom / 2);
          paint();
        });
        const pan = document.createElement('input');
        pan.type = 'range';
        pan.min = '0';
        pan.max = '10000';
        pan.setAttribute('aria-label', 'Pan waveform');
        pan.oninput = () => {
          center = +pan.value / 10000;
          paint();
        };
        bar.append(arm, halt, reset, picker, add, protocol, mode, uartLabel, csv, dump);
        nav.append(plus, minus, fit, pan, detail);
        root.append(bar, channels, waveform, nav, log);
        /** @param {Pin} pin */
        function addPin(pin) {
          if (active || data.length) {
            detail.textContent = chinese()
              ? '先停止并清空采集，再换引脚。'
              : 'Stop and clear this capture before changing pins.';
            return;
          }
          if (pins.length >= 16 || pins.some((p) => p.id === pin.id)) return;
          pins.push(pin);
          update('Ready');
        }
        ctx.pinAction({
          id: 'logic.add',
          title: 'Add to Logic Analyzer',
          run: (pin) => {
            ctx.open('logic');
            addPin(pin);
            queueMicrotask(() => {
              if (!ctx.signal.aborted) root.scrollIntoView({ block: 'nearest' });
            });
          },
        });
        function clear() {
          data.length = 0;
          cursors = [];
          truncated = 0;
          origin = end = 0;
          zoom = 1;
          center = 0.5;
          log.textContent = '';
        }
        /** @param {string} state */
        function update(state) {
          const locked = active || data.length > 0;
          for (const c of [picker, add, mode, protocol, uart]) c.disabled = locked;
          reset.disabled = active;
          arm.disabled = active;
          halt.disabled = !stop;
          mode.hidden = protocol.value !== 'spi';
          csv.disabled = active || !data.length;
          dump.disabled = csv.disabled || !pins.length;
          phase = state;
          status.textContent = tr(state);
          status.style.color = truncated ? '#ffad86' : '#bcf69e';
          channels.replaceChildren(status, readout);
          for (const [i, p] of pins.entries()) {
            const tag = button(p.label, () => {
              pins.splice(i, 1);
              update('Ready');
            });
            tag.title = (chinese() ? '移除 ' : 'Remove ') + p.label;
            tag.style.color = colors[i % colors.length];
            tag.disabled = locked;
            channels.append(tag);
          }
          schedule();
        }
        protocol.onchange = () => update('Ready');
        // The same command is available to the shell and external experiment plugins.
        ctx.command('logic.capture', async (arg) => {
          const request = /** @type {{generation?:number,pins?:unknown[]}|null} */ (arg);
          const ids = request?.pins;
          const { snapshot, controlled } = ctx.view();
          if (controlled || !snapshot || snapshot.generation !== request?.generation)
            throw Error('Session changed');
          if (!Array.isArray(ids) || !ids.length || ids.length > 16 || new Set(ids).size !== ids.length)
            throw Error('Expected 1–16 distinct digital pins');
          const next = ids.map((id) => {
            const pin = meta.pins.find((p) => p.id === id);
            if (!pin) throw Error('Unknown pin');
            return pin;
          });
          ctx.open('logic');
          if (active || data.length) throw Error('Stop and clear the previous capture first.');
          pins.splice(0, pins.length, ...next);
          protocol.value = 'off';
          uart.checked = false;
          await start();
          if (!stop || generation !== snapshot.generation)
            throw Error(status.textContent || 'Could not start capture');
          return stop;
        });
        async function start() {
          const { snapshot, controlled } = ctx.view();
          if (!snapshot || controlled || ctx.host.lastLoad?.target !== meta.id) {
            update('Load firmware and release debugger control first');
            return;
          }
          const ids = pins.map((p) => p.id);
          const [clock, wire, select] = ids;
          /** @type {Options} */ const options = { pins: ids, uart: uart.checked };
          if (protocol.value === 'spi') {
            if (!select) {
              update('Add CLK, DATA and CS in order');
              return;
            }
            options.bus = {
              kind: 'spi',
              clock,
              data: wire,
              select,
              mode: /** @type {0|1|2|3} */ (+mode.value),
            };
          } else if (protocol.value === 'i2c') {
            if (!wire) {
              update('Add SCL and SDA in order');
              return;
            }
            options.bus = { kind: 'i2c', clock, data: wire };
          }
          if (!ids.length && !uart.checked) {
            update('Select a pin or UART');
            return;
          }
          active = true;
          update('Arming…');
          try {
            const release = await ctx.signals.subscribe(options, (b) => {
              if (b.initial) {
                clear();
                generation = b.generation;
                origin = end = b.seconds;
              }
              if (b.generation !== generation) return;
              const take = Math.max(0, Math.min(b.events.length, LIMIT - data.length));
              data.push(...b.events.slice(0, take));
              truncated += b.dropped + b.events.length - take;
              end = truncated ? (data.at(-1)?.seconds ?? origin) : b.seconds;
              if (b.ended) {
                active = false;
                stop = undefined;
                update(truncated ? `Incomplete · ${truncated} omitted` : b.ended);
              } else if (data.length >= LIMIT && stop) {
                const release = stop;
                stop = undefined;
                void release().catch(ctx.error);
              }
              schedule();
            });
            if (active) {
              stop = release;
              update('Capturing');
            }
          } catch (e) {
            active = false;
            stop = undefined;
            update(String(e));
          }
        }
        function schedule() {
          if (!frame && !ctx.signal.aborted)
            frame = requestAnimationFrame(() => {
              frame = 0;
              paint();
            });
        }
        function range() {
          const total = Math.max(end - origin, 1e-12),
            span = total / zoom;
          center = Math.max(0.5 / zoom, Math.min(1 - 0.5 / zoom, center));
          return { left: origin + center * total - span / 2, span };
        }
        waveform.onclick = (e) => {
          const { left, span } = range();
          const width = waveform.clientWidth - 90;
          if (width <= 0 || e.offsetX < 76 || !data.length) return;
          const t = left + Math.min(1, (e.offsetX - 76) / width) * span;
          let near = t,
            dist = (span * 7) / width;
          for (const point of data)
            if (Math.abs(point.seconds - t) < dist) {
              near = point.seconds;
              dist = Math.abs(near - t);
            }
          if (cursors.length === 2) cursors = [];
          cursors.push(near);
          paint();
        };
        function paint() {
          const w = waveform.clientWidth;
          if (w < 110) return;
          const h = 32 + Math.max(1, pins.length) * 32;
          const dpr = window.devicePixelRatio || 1;
          waveform.width = Math.round(w * dpr);
          waveform.height = Math.round(h * dpr);
          waveform.style.height = h + 'px';
          const g = waveform.getContext('2d');
          if (!g) return;
          g.scale(dpr, dpr);
          g.fillStyle = '#0b131a';
          g.fillRect(0, 0, w, h);
          g.font = '12px monospace';
          const { left, span } = range(),
            width = w - 90;
          pan.disabled = zoom === 1;
          pan.value = String(center * 10000);
          const divisions = Math.max(1, Math.floor(width / 132));
          for (let i = 0; i <= divisions; i++) {
            const x = 76 + (i * width) / divisions;
            g.fillStyle = '#233643';
            g.fillRect(x, 21, 1, h - 21);
            g.fillStyle = '#9aafbd';
            g.textAlign = i === divisions ? 'right' : 'left';
            g.fillText(duration(Math.max(0, left - origin + (i * span) / divisions)), x, 16);
          }
          g.textAlign = 'left';
          let transitions = 0;
          for (const [i, p] of pins.entries()) {
            const mid = 39 + i * 32,
              color = colors[i % colors.length];
            g.fillStyle = color;
            g.fillText(p.label, 7, mid + 4);
            let x = 76,
              y = mid,
              level = 'floating';
            /** @param {number} to */
            function segment(to) {
              if (!g) return;
              g.strokeStyle = level === 'conflict' ? '#ff8469' : color;
              g.lineWidth = 1.6;
              g.setLineDash(level === 'floating' || level === 'conflict' ? [4, 4] : []);
              g.beginPath();
              g.moveTo(x, y);
              g.lineTo(to, y);
              g.stroke();
            }
            for (const e of data) {
              if (e.kind !== 'pin' || e.channel !== p.id) continue;
              transitions++;
              const next = 76 + ((e.seconds - left) * width) / span;
              if (next > w - 14) continue;
              if (next >= 76) segment(next);
              const row = mid + (e.value === 'high' ? -9 : e.value === 'low' ? 9 : 0);
              if (next > 76) {
                g.fillStyle = color;
                g.fillRect(next, Math.min(y, row), 1, Math.abs(y - row));
              }
              x = Math.max(76, next);
              y = row;
              level = e.value;
            }
            if (data.length) segment(w - 14);
          }
          if (!pins.length) {
            g.fillStyle = '#96afbd';
            g.fillText('Add a pin or right-click a pin on the canvas.', 12, 43);
          }
          for (const [i, t] of cursors.entries()) {
            const x = 76 + ((t - left) * width) / span;
            if (x < 76 || x > w - 14) continue;
            g.fillStyle = '#ffcc7e';
            g.fillRect(x, 20, 1, h - 20);
            g.fillText(i ? 'B' : 'A', x - 8, 30);
          }
          readout.textContent = `${Math.max(0, transitions - pins.length)} ${chinese() ? '个边沿' : 'edges'} · ${duration(end - origin)}${data.length ? ` · ${chinese() ? '代次' : 'gen'} ${generation}` : ''}`;
          detail.textContent = cursors.length
            ? `A ${duration(Math.max(0, cursors[0] - origin))}` +
              (cursors.length > 1
                ? ` · B ${duration(Math.max(0, cursors[1] - origin))} · Δ ${duration(Math.abs(cursors[1] - cursors[0]))}`
                : chinese()
                  ? ' · 点击设置 B'
                  : ' · click for B')
            : chinese()
              ? '点击测量 A → B · 虚线表示 Z / X'
              : 'Click to measure A → B · dotted = Z / X';
          const bus = data.filter((e) => e.kind !== 'pin');
          log.textContent =
            bus
              .slice(0, 96)
              .map(
                (e) =>
                  `${duration(e.seconds - origin).padStart(11)}  ${e.channel}  ${e.kind}  ${typeof e.value === 'number' ? '0x' + e.value.toString(16).padStart(2, '0') : e.value}${e.kind === 'i2c' ? (e.flags ? ' NACK' : ' ACK') : ''}`,
              )
              .join('\n') + (bus.length > 96 ? `\n… ${bus.length - 96} more in CSV` : '');
          log.hidden = !bus.length;
        }
        const resize = new ResizeObserver(schedule);
        resize.observe(root);
        const named = [picker, protocol, mode, pan, waveform].map((el) => ({
          el,
          label: el.getAttribute('aria-label') || '',
        }));
        function relabel() {
          for (const { el, label } of named) el.setAttribute('aria-label', tr(label));
          root.querySelectorAll('button[data-caption]').forEach((b) => {
            b.textContent = tr(b.getAttribute('data-caption') || '');
          });
          protocol.options[0].text = tr('Digital');
          for (let i = 0; i < 4; i++) mode.options[i].text = (chinese() ? '模式 ' : 'Mode ') + i;
          if (uartLabel.lastChild)
            uartLabel.lastChild.textContent =
              meta.family === 'esp32s3'
                ? chinese()
                  ? ' UART 发送边沿'
                  : ' UART TX edges'
                : chinese()
                  ? ' UART 字节'
                  : ' UART bytes';
          update(phase);
        }
        const language = new MutationObserver(relabel);
        language.observe(document.documentElement, { attributes: true, attributeFilter: ['lang'] });
        relabel();
        return () => {
          language.disconnect();
          resize.disconnect();
          cancelAnimationFrame(frame);
        };
      },
    });
  },
};
export default analyzer;
