<script lang="ts">
  import { translate as tr } from './locale';
  import { onDestroy } from 'svelte';
  import type { Scalar } from '@boardecho/protocol';

  let {
    values,
    send,
  }: {
    values: Record<string, Scalar>;
    send: (key: string, value: Scalar) => void;
  } = $props();

  // Orientation in degrees (aerospace Z-Y-X: yaw, pitch, roll).
  let roll = $state(0);
  let pitch = $state(0);
  let yaw = $state(0);
  // Gravity magnitude in g (1.0 = Earth resting +Z, 0.0 = free-fall).
  let gravity = $state(1.0);
  // Additional linear acceleration in sensor body frame (g).
  let linX = $state(0);
  let linY = $state(0);
  let linZ = $state(0);
  // Manual steady angular velocity bias (deg/s).
  let gyroX = $state(0);
  let gyroY = $state(0);
  let gyroZ = $state(0);
  // Transient angular velocity from live mouse dragging (deg/s).
  let dragGx = 0;
  let dragGy = 0;
  let dragGz = 0;

  let dragging = $state(false);
  let lastX = 0;
  let lastY = 0;
  let lastMoveMs = 0;
  let lastEmitMs = 0;
  let settleTimer: ReturnType<typeof setTimeout> | undefined;
  let canvasEl: HTMLCanvasElement | undefined = $state();

  const DEG = Math.PI / 180;

  function computeMotion() {
    const r = roll * DEG;
    const p = pitch * DEG;
    // Proper acceleration of gravity (0, 0, +g) rotated into sensor body frame.
    const gravX = -Math.sin(p) * gravity;
    const gravY = Math.sin(r) * Math.cos(p) * gravity;
    const gravZ = Math.cos(r) * Math.cos(p) * gravity;
    return {
      axMg: Math.round((gravX + linX) * 1000),
      ayMg: Math.round((gravY + linY) * 1000),
      azMg: Math.round((gravZ + linZ) * 1000),
      gxMdps: Math.round((gyroX + dragGx) * 1000),
      gyMdps: Math.round((gyroY + dragGy) * 1000),
      gzMdps: Math.round((gyroZ + dragGz) * 1000),
    };
  }

  function emitNow(force = false) {
    const now = performance.now();
    if (!force && now - lastEmitMs < 40) return;
    lastEmitMs = now;
    const m = computeMotion();
    send('imu', `${m.axMg},${m.ayMg},${m.azMg},${m.gxMdps},${m.gyMdps},${m.gzMdps}`);
  }

  function wrapAngle(deg: number) {
    let a = ((deg + 180) % 360 + 360) % 360 - 180;
    return Math.round(a * 10) / 10;
  }

  function onPointerDown(e: PointerEvent) {
    if (e.button !== 0 && e.button !== 2) return;
    e.stopPropagation();
    e.preventDefault();
    dragging = true;
    lastX = e.clientX;
    lastY = e.clientY;
    lastMoveMs = performance.now();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }

  function onPointerMove(e: PointerEvent) {
    if (!dragging) return;
    e.stopPropagation();
    const now = performance.now();
    const dx = e.clientX - lastX;
    const dy = e.clientY - lastY;
    const dt = Math.max(0.016, (now - lastMoveMs) / 1000);
    lastX = e.clientX;
    lastY = e.clientY;
    lastMoveMs = now;

    let dRoll = 0;
    let dPitch = 0;
    let dYaw = 0;
    if (e.shiftKey || (e.buttons & 2) !== 0) {
      dYaw = dx * 0.9;
      yaw = wrapAngle(yaw + dYaw);
    } else {
      dRoll = dx * 0.85;
      dPitch = dy * 0.85;
      roll = wrapAngle(roll + dRoll);
      pitch = Math.max(-89, Math.min(89, Math.round((pitch + dPitch) * 10) / 10));
    }
    dragGx = Math.max(-250, Math.min(250, dRoll / dt));
    dragGy = Math.max(-250, Math.min(250, dPitch / dt));
    dragGz = Math.max(-250, Math.min(250, dYaw / dt));
    emitNow(false);

    clearTimeout(settleTimer);
    settleTimer = setTimeout(() => {
      if (dragGx !== 0 || dragGy !== 0 || dragGz !== 0) {
        dragGx = 0;
        dragGy = 0;
        dragGz = 0;
        emitNow(true);
      }
    }, 120);
  }

  function endDrag(e?: PointerEvent) {
    if (!dragging) return;
    if (e) e.stopPropagation();
    dragging = false;
    clearTimeout(settleTimer);
    dragGx = 0;
    dragGy = 0;
    dragGz = 0;
    emitNow(true);
  }

  function resetLevel() {
    roll = 0;
    pitch = 0;
    yaw = 0;
    gravity = 1.0;
    linX = 0;
    linY = 0;
    linZ = 0;
    gyroX = 0;
    gyroY = 0;
    gyroZ = 0;
    dragGx = 0;
    dragGy = 0;
    dragGz = 0;
    emitNow(true);
  }

  function preset(r: number, p: number, y: number, g = 1.0) {
    roll = r;
    pitch = p;
    yaw = y;
    gravity = g;
    dragGx = 0;
    dragGy = 0;
    dragGz = 0;
    emitNow(true);
  }

  // 3D perspective projection helper (zero external dependencies).
  type Vec3 = [number, number, number];
  function rotBodyToWorld(v: Vec3, rDeg: number, pDeg: number, yDeg: number): Vec3 {
    const cr = Math.cos(rDeg * DEG),
      sr = Math.sin(rDeg * DEG);
    const cp = Math.cos(pDeg * DEG),
      sp = Math.sin(pDeg * DEG);
    const cy = Math.cos(yDeg * DEG),
      sy = Math.sin(yDeg * DEG);
    // Rx(roll)
    const y1 = v[1] * cr - v[2] * sr;
    const z1 = v[1] * sr + v[2] * cr;
    const x1 = v[0];
    // Ry(pitch)
    const x2 = x1 * cp + z1 * sp;
    const z2 = -x1 * sp + z1 * cp;
    const y2 = y1;
    // Rz(yaw)
    return [x2 * cy - y2 * sy, x2 * sy + y2 * cy, z2];
  }

  function project(w: Vec3, width: number, height: number): [number, number, number] {
    // Fixed isometric-like camera looking slightly down at origin.
    const camPitch = 28 * DEG;
    const camYaw = -35 * DEG;
    const cy = Math.cos(camYaw),
      sy = Math.sin(camYaw);
    const x1 = w[0] * cy - w[1] * sy;
    const y1 = w[0] * sy + w[1] * cy;
    const z1 = w[2];
    const cp = Math.cos(camPitch),
      sp = Math.sin(camPitch);
    const y2 = y1 * cp - z1 * sp;
    const z2 = y1 * sp + z1 * cp;
    const dist = 4.6;
    const depth = dist - y2;
    const scale = (Math.min(width, height) * 1.48) / Math.max(1.2, depth);
    return [width / 2 + x1 * scale, height / 2 - z2 * scale, depth];
  }

  function drawScene(el: HTMLCanvasElement, rDeg: number, pDeg: number, yDeg: number, grav: number) {
    const ctx = el.getContext('2d');
    if (!ctx) return;
    const W = el.width;
    const H = el.height;
    ctx.clearRect(0, 0, W, H);

    // Background radial glow
    const bg = ctx.createRadialGradient(W / 2, H / 2, 10, W / 2, H / 2, W * 0.7);
    bg.addColorStop(0, '#132a33');
    bg.addColorStop(1, '#0b171d');
    ctx.fillStyle = bg;
    ctx.fillRect(0, 0, W, H);

    // Reference ground grid at z = -0.85
    ctx.strokeStyle = 'rgba(72, 178, 170, 0.16)';
    ctx.lineWidth = 1;
    for (let i = -2; i <= 2; i++) {
      const a1 = project([i * 0.55, -1.1, -0.85], W, H);
      const a2 = project([i * 0.55, 1.1, -0.85], W, H);
      ctx.beginPath();
      ctx.moveTo(a1[0], a1[1]);
      ctx.lineTo(a2[0], a2[1]);
      ctx.stroke();

      const b1 = project([-1.1, i * 0.55, -0.85], W, H);
      const b2 = project([1.1, i * 0.55, -0.85], W, H);
      ctx.beginPath();
      ctx.moveTo(b1[0], b1[1]);
      ctx.lineTo(b2[0], b2[1]);
      ctx.stroke();
    }

    // 3D IMU PCB box (width=1.4, depth=1.0, thickness=0.14)
    const hx = 0.72,
      hy = 0.52,
      hz = 0.08;
    const corners: Vec3[] = [
      [-hx, -hy, -hz],
      [hx, -hy, -hz],
      [hx, hy, -hz],
      [-hx, hy, -hz],
      [-hx, -hy, hz],
      [hx, -hy, hz],
      [hx, hy, hz],
      [-hx, hy, hz],
    ];
    const world = corners.map((c) => rotBodyToWorld(c, rDeg, pDeg, yDeg));
    const proj = world.map((w) => project(w, W, H));

    const faces: { idx: [number, number, number, number]; fill: string; stroke: string }[] = [
      { idx: [4, 5, 6, 7], fill: '#1a6c68', stroke: '#5eead4' }, // Top PCB (+Z)
      { idx: [0, 3, 2, 1], fill: '#103b3e', stroke: '#2c6c70' }, // Bottom PCB (-Z)
      { idx: [0, 1, 5, 4], fill: '#145153', stroke: '#3f9c97' },
      { idx: [2, 3, 7, 6], fill: '#145153', stroke: '#3f9c97' },
      { idx: [1, 2, 6, 5], fill: '#195e60', stroke: '#4db3ad' },
      { idx: [3, 0, 4, 7], fill: '#114749', stroke: '#3a8c88' },
    ];
    const sorted = faces
      .map((f) => ({
        ...f,
        depth: (proj[f.idx[0]][2] + proj[f.idx[1]][2] + proj[f.idx[2]][2] + proj[f.idx[3]][2]) / 4,
      }))
      .sort((a, b) => b.depth - a.depth);

    for (const f of sorted) {
      ctx.beginPath();
      ctx.moveTo(proj[f.idx[0]][0], proj[f.idx[0]][1]);
      for (let k = 1; k < 4; k++) ctx.lineTo(proj[f.idx[k]][0], proj[f.idx[k]][1]);
      ctx.closePath();
      ctx.fillStyle = f.fill;
      ctx.fill();
      ctx.strokeStyle = f.stroke;
      ctx.lineWidth = 1;
      ctx.stroke();
    }

    // QFN IC chip package on top face (+Z)
    const topNormal = rotBodyToWorld([0, 0, 1], rDeg, pDeg, yDeg);
    const chipVis = project(topNormal, W, H)[2] < project([0, 0, 0], W, H)[2];
    if (chipVis) {
      const ch = 0.24;
      const cz = hz + 0.025;
      const ic = [
        [-ch, -ch, cz],
        [ch, -ch, cz],
        [ch, ch, cz],
        [-ch, ch, cz],
      ].map((c) => project(rotBodyToWorld(c as Vec3, rDeg, pDeg, yDeg), W, H));
      ctx.beginPath();
      ctx.moveTo(ic[0][0], ic[0][1]);
      for (let k = 1; k < 4; k++) ctx.lineTo(ic[k][0], ic[k][1]);
      ctx.closePath();
      ctx.fillStyle = '#0e171d';
      ctx.fill();
      ctx.strokeStyle = '#94a3b8';
      ctx.lineWidth = 1;
      ctx.stroke();
    }

    // Sensor body axes (+X red, +Y green, +Z cyan/blue)
    const origin = project([0, 0, 0], W, H);
    const axes: { v: Vec3; color: string; label: string }[] = [
      { v: [1.15, 0, 0], color: '#f87171', label: '+X' },
      { v: [0, 0.95, 0], color: '#4ade80', label: '+Y' },
      { v: [0, 0, 0.85], color: '#38bdf8', label: '+Z' },
    ];
    ctx.font = 'bold 10px monospace';
    for (const ax of axes) {
      const tip = project(rotBodyToWorld(ax.v, rDeg, pDeg, yDeg), W, H);
      ctx.strokeStyle = ax.color;
      ctx.lineWidth = 1.8;
      ctx.beginPath();
      ctx.moveTo(origin[0], origin[1]);
      ctx.lineTo(tip[0], tip[1]);
      ctx.stroke();
      ctx.fillStyle = ax.color;
      ctx.fillText(ax.label, tip[0] + 3, tip[1] + 3);
    }

    // World gravity arrow (amber, pointing down -Z)
    if (grav > 0.02) {
      const gLen = Math.min(0.95, 0.35 + grav * 0.28);
      const gTop = project([-0.95, -0.95, 0.35], W, H);
      const gBot = project([-0.95, -0.95, 0.35 - gLen], W, H);
      ctx.strokeStyle = '#fbbf24';
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(gTop[0], gTop[1]);
      ctx.lineTo(gBot[0], gBot[1]);
      ctx.stroke();
      ctx.fillStyle = '#fbbf24';
      ctx.fillText(`g=${grav.toFixed(1)}`, gBot[0] - 10, gBot[1] + 11);
    }
  }

  $effect(() => {
    if (canvasEl) drawScene(canvasEl, roll, pitch, yaw, gravity);
  });

  const liveAx = $derived(Number(values.ax_mg ?? 0) / 1000);
  const liveAy = $derived(Number(values.ay_mg ?? 0) / 1000);
  const liveAz = $derived(Number(values.az_mg ?? 1000) / 1000);
  const liveGx = $derived(Number(values.gx_mdps ?? 0) / 1000);
  const liveGy = $derived(Number(values.gy_mdps ?? 0) / 1000);
  const liveGz = $derived(Number(values.gz_mdps ?? 0) / 1000);

  onDestroy(() => clearTimeout(settleTimer));
</script>

<div class="imu3d nodrag nopan" data-testid="imu3d-widget">
  <div class="viewport-wrap">
    <canvas
      bind:this={canvasEl}
      width="220"
      height="136"
      class:dragging
      aria-label="{$tr('3D IMU orientation canvas (drag to tilt, Shift+drag to yaw)')}"
      onpointerdown={onPointerDown}
      onpointermove={onPointerMove}
      onpointerup={endDrag}
      onpointercancel={endDrag}
      oncontextmenu={(e) => e.preventDefault()}
    ></canvas>
    <div class="hud-top">
      <span>R {roll.toFixed(0)}° · P {pitch.toFixed(0)}° · Y {yaw.toFixed(0)}°</span>
    </div>
    <div class="hud-hint">{$tr('Drag 3D · Shift+Drag Yaw')}</div>
  </div>

  <div class="readout-row">
    <span title="{$tr('Accelerometer X/Y/Z in g')}">
      A <b>{liveAx.toFixed(2)}</b> <b>{liveAy.toFixed(2)}</b> <b>{liveAz.toFixed(2)}</b>g
    </span>
    <span title="{$tr('Gyroscope X/Y/Z in deg/s')}">
      G <b>{liveGx.toFixed(0)}</b> <b>{liveGy.toFixed(0)}</b> <b>{liveGz.toFixed(0)}</b>°/s
    </span>
  </div>

  <div class="quick-bar">
    <button type="button" onclick={resetLevel}>{$tr('Level')}</button>
    <button type="button" onclick={() => preset(0, 35, yaw, gravity)}>{$tr('Tilt +X')}</button>
    <button type="button" onclick={() => preset(35, 0, yaw, gravity)}>{$tr('Tilt +Y')}</button>
    <button type="button" onclick={() => preset(roll, pitch, yaw, 0)}>0g</button>
  </div>

  <div class="sliders">
    <label>
      <span>{$tr('Gravity')}</span>
      <input
        type="range"
        aria-label="{$tr('Gravity (g)')}"
        min="0"
        max="3"
        step="0.05"
        bind:value={gravity}
        oninput={() => emitNow(false)}
        onchange={() => emitNow(true)}
      />
      <code>{gravity.toFixed(2)}g</code>
    </label>
    <label>
      <span>{$tr('Accel X')}</span>
      <input
        type="range"
        aria-label="{$tr('Linear Accel X (g)')}"
        min="-2"
        max="2"
        step="0.05"
        bind:value={linX}
        oninput={() => emitNow(false)}
        onchange={() => emitNow(true)}
      />
      <code>{linX.toFixed(2)}g</code>
    </label>
    <label>
      <span>{$tr('Accel Y')}</span>
      <input
        type="range"
        aria-label="{$tr('Linear Accel Y (g)')}"
        min="-2"
        max="2"
        step="0.05"
        bind:value={linY}
        oninput={() => emitNow(false)}
        onchange={() => emitNow(true)}
      />
      <code>{linY.toFixed(2)}g</code>
    </label>
    <label>
      <span>{$tr('Accel Z')}</span>
      <input
        type="range"
        aria-label="{$tr('Linear Accel Z (g)')}"
        min="-2"
        max="2"
        step="0.05"
        bind:value={linZ}
        oninput={() => emitNow(false)}
        onchange={() => emitNow(true)}
      />
      <code>{linZ.toFixed(2)}g</code>
    </label>
    <details class="gyro-sliders">
      <summary>{$tr('Gyro bias (°/s)')}</summary>
      <label>
        <span>{$tr('Gyro X')}</span>
        <input
          type="range"
          aria-label="{$tr('Gyro X (deg/s)')}"
          min="-250"
          max="250"
          step="5"
          bind:value={gyroX}
          oninput={() => emitNow(false)}
          onchange={() => emitNow(true)}
        />
        <code>{gyroX}</code>
      </label>
      <label>
        <span>{$tr('Gyro Y')}</span>
        <input
          type="range"
          aria-label="{$tr('Gyro Y (deg/s)')}"
          min="-250"
          max="250"
          step="5"
          bind:value={gyroY}
          oninput={() => emitNow(false)}
          onchange={() => emitNow(true)}
        />
        <code>{gyroY}</code>
      </label>
      <label>
        <span>{$tr('Gyro Z')}</span>
        <input
          type="range"
          aria-label="{$tr('Gyro Z (deg/s)')}"
          min="-250"
          max="250"
          step="5"
          bind:value={gyroZ}
          oninput={() => emitNow(false)}
          onchange={() => emitNow(true)}
        />
        <code>{gyroZ}</code>
      </label>
    </details>
  </div>
</div>

<style>
  .imu3d {
    width: 224px;
    display: flex;
    flex-direction: column;
    gap: 5px;
    text-align: left;
    user-select: none;
  }
  .viewport-wrap {
    position: relative;
    border-radius: 5px;
    overflow: hidden;
    border: 1px solid #2b5c63;
    background: #0b171d;
  }
  canvas {
    display: block;
    width: 220px;
    height: 136px;
    cursor: grab;
    touch-action: none;
  }
  canvas.dragging {
    cursor: grabbing;
  }
  .hud-top {
    position: absolute;
    top: 3px;
    left: 5px;
    font: 600 9px/1.2 monospace;
    color: #9be8d8;
    pointer-events: none;
    text-shadow: 0 1px 2px #000;
  }
  .hud-hint {
    position: absolute;
    bottom: 3px;
    right: 5px;
    font: 9px/1.2 sans-serif;
    color: rgba(180, 214, 218, 0.72);
    pointer-events: none;
  }
  .readout-row {
    display: flex;
    justify-content: space-between;
    gap: 4px;
    font: 9px/1.3 monospace;
    color: #9eb8bc;
    background: #12262c;
    border-radius: 3px;
    padding: 3px 5px;
  }
  .readout-row b {
    color: #bcf9d8;
    font-weight: 600;
  }
  .quick-bar {
    display: flex;
    gap: 4px;
  }
  .quick-bar button {
    flex: 1;
    font-size: 9px;
    padding: 2px 4px;
  }
  .sliders {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .sliders label {
    display: grid;
    grid-template-columns: 44px 1fr 38px;
    align-items: center;
    gap: 4px;
    font: 9px/1.2 monospace;
    color: #b5cfd3;
  }
  .sliders input[type='range'] {
    width: 100%;
    height: 12px;
    margin: 0;
    accent-color: #39c0b5;
  }
  .sliders code {
    text-align: right;
    color: #bcf9d8;
    font-size: 9px;
  }
  .gyro-sliders summary {
    cursor: pointer;
    font: 9px/1.3 sans-serif;
    color: #8bb5bc;
    margin-top: 2px;
  }
</style>
