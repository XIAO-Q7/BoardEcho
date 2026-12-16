<script lang="ts">
  import { translate as tr } from './locale';
  import type { Params } from './part-config';
  let { params }: { params: Params } = $props();
  const wave = $derived(String(params.wave ?? 'sine'));
  const hz = $derived(Number(params.hz ?? 50));
  const offset = $derived(Number(params.offset_mv ?? 1650));
  const phase = $derived(Number(params.phase_deg ?? 0));
  const amp = $derived(wave === 'dc' ? 0 : Number(params.amplitude_mv ?? 500));
  // Graphic preview only. Actual voltage is evaluated at the ADC in the kernel.
  const path = $derived.by(() => {
    const points: string[] = [];
    for (let i = 0; i <= 256; i++) {
      const t = i / 128 + phase / 360;
      const p = t - Math.floor(t);
      const f =
        wave === 'sine'
          ? Math.sin(p * 2 * Math.PI)
          : wave === 'square'
            ? p < 0.5
              ? 1
              : -1
            : wave === 'triangle'
              ? 1 - 4 * Math.abs(p - 0.5)
              : wave === 'saw'
                ? 2 * p - 1
                : 0;
      points.push(`${i},${(64 - (60 * (offset + amp * f)) / 3300).toFixed(2)}`);
    }
    return points.join(' ');
  });
</script>

<div class="generator" data-wave={wave}>
  <div><strong>{wave.toUpperCase()}</strong><span>{wave === 'dc' ? $tr('DC') : `${hz} Hz · ${phase}°`}</span></div>
  <svg viewBox="0 0 256 68" role="img" aria-label="{$tr('Output preview, two periods')}">
    <path d="M0 4H256M0 34H256M0 64H256M64 0V68M128 0V68M192 0V68" stroke="#22434b" fill="none" />
    <polyline points={path} stroke="#76efd2" stroke-width="2.4" fill="none" />
  </svg>
  <div>
    <span>{((offset - amp) / 1000).toFixed(3)} V</span><span>{((offset + amp) / 1000).toFixed(3)} V</span>
  </div>
</div>

<style>
  .generator {
    box-sizing: border-box;
    width: 194px;
    max-width: 100%;
    border: 1px solid #385760;
    border-radius: 7px;
    background: #0b1a20;
    color: #cbe3e9;
    padding: 7px 9px;
    font: 11px/1.3 var(--mono);
  }
  .generator div {
    display: flex;
    justify-content: space-between;
    gap: 5px;
    align-items: center;
  }
  strong {
    color: #76efd2;
    font-size: 10px;
  }
  svg {
    width: 100%;
    display: block;
    margin: 5px 0;
  }
</style>
