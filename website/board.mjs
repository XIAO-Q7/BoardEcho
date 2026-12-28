// A front-panel illustration, not a mechanical drawing. The LED and the switch
// are separate layers so their only connection is through the simulated MCU.
const copies = (count, draw) => Array.from({ length: count }, (_, i) => draw(i)).join('');
const fmt = (n) => Number(n.toFixed(2));
const hdrX = (k) => 77.5 + 15 * k;
const mcuTopX = (i) => 250 - 47.825 + 6.4 * i;
const mcuBotX = (j) => 250 - 48.175 + 6.4 * j;
const mcuLeftY = (j) => 119 - 48.175 + 6.4 * j;
const mcuRightY = (j) => 119 - 47.825 + 6.4 * j;

const traces = [];
const vias = [];

// Top & bottom 12-lane pin-aligned 45-degree fan-out (MCU pins 2..13 <-> headers 6..17).
for (let idx = 0; idx < 6; idx++) {
  const x1 = mcuTopX(2 + idx),
    x2 = hdrX(6 + idx),
    dx = Math.abs(x2 - x1);
  if (dx <= 24) {
    const yMid = 26 + (5 - idx) * 1.4;
    traces.push(`M${fmt(x1)} 52V${fmt(yMid + dx)}L${fmt(x2)} ${fmt(yMid)}V22`);
  } else {
    const yH = 44.5 - idx * 3.2,
      d1 = Math.min(5, 52 - yH),
      d2 = Math.min(6, yH - 24);
    traces.push(
      `M${fmt(x1)} 52V${fmt(yH + d1)}L${fmt(x1 - d1)} ${fmt(yH)}H${fmt(x2 + d2)}L${fmt(x2)} ${fmt(yH - d2)}V22`,
    );
  }

  const rx1 = mcuTopX(13 - idx),
    rx2 = hdrX(17 - idx),
    rdx = Math.abs(rx2 - rx1);
  if (rdx <= 24) {
    const yMid = 26 + (5 - idx) * 1.4;
    traces.push(`M${fmt(rx1)} 52V${fmt(yMid + rdx)}L${fmt(rx2)} ${fmt(yMid)}V22`);
  } else {
    const yH = 44.5 - idx * 3.2,
      d1 = Math.min(5, 52 - yH),
      d2 = Math.min(6, yH - 24);
    traces.push(
      `M${fmt(rx1)} 52V${fmt(yH + d1)}L${fmt(rx1 + d1)} ${fmt(yH)}H${fmt(rx2 - d2)}L${fmt(rx2)} ${fmt(yH - d2)}V22`,
    );
  }

  const bx1 = mcuBotX(2 + idx),
    bx2 = hdrX(6 + idx),
    bdx = Math.abs(bx2 - bx1);
  if (bdx <= 23) {
    const yMid = 211 - (5 - idx) * 1.4;
    traces.push(`M${fmt(bx1)} 186V${fmt(yMid - bdx)}L${fmt(bx2)} ${fmt(yMid)}V215`);
  } else {
    const yH = 193.5 + idx * 3.2,
      d1 = Math.min(5, yH - 186),
      d2 = Math.min(6, 213 - yH);
    traces.push(
      `M${fmt(bx1)} 186V${fmt(yH - d1)}L${fmt(bx1 - d1)} ${fmt(yH)}H${fmt(bx2 + d2)}L${fmt(bx2)} ${fmt(yH + d2)}V215`,
    );
  }

  const brx1 = mcuBotX(13 - idx),
    brx2 = hdrX(17 - idx),
    brdx = Math.abs(brx2 - brx1);
  if (brdx <= 23) {
    const yMid = 211 - (5 - idx) * 1.4;
    traces.push(`M${fmt(brx1)} 186V${fmt(yMid - brdx)}L${fmt(brx2)} ${fmt(yMid)}V215`);
  } else {
    const yH = 193.5 + idx * 3.2,
      d1 = Math.min(5, yH - 186),
      d2 = Math.min(6, 213 - yH);
    traces.push(
      `M${fmt(brx1)} 186V${fmt(yH - d1)}L${fmt(brx1 + d1)} ${fmt(yH)}H${fmt(brx2 - d2)}L${fmt(brx2)} ${fmt(yH + d2)}V215`,
    );
  }
}

// Upper-left & lower-right 3-lane side bundles (zero crossing, clear of silkscreen).
traces.push(`M182 ${fmt(mcuLeftY(0))}H160.5L152.5 ${fmt(mcuLeftY(0) - 8)}V22`);
traces.push(`M182 ${fmt(mcuLeftY(1))}H155.5L137.5 ${fmt(mcuLeftY(1) - 18)}V22`);
traces.push(
  `M182 ${fmt(mcuLeftY(2))}H156.5L136.5 ${fmt(mcuLeftY(2) - 20)}H130.5L122.5 ${fmt(mcuLeftY(2) - 28)}V22`,
);
traces.push(`M318 ${fmt(mcuRightY(14))}H339.5L347.5 ${fmt(mcuRightY(14) + 8)}V215`);
traces.push(`M318 ${fmt(mcuRightY(13))}H348.5L362.5 ${fmt(mcuRightY(13) + 14)}V215`);
traces.push(`M318 ${fmt(mcuRightY(12))}H357.5L377.5 ${fmt(mcuRightY(12) + 20)}V215`);

// Decoupling capacitors (MCU pins -> cap pads -> GND vias).
traces.push(`M182 ${fmt(mcuLeftY(13))}H172L169.5 151.5H166`, `M182 ${fmt(mcuLeftY(15))}H172L169.5 164.5H166`);
traces.push('M150 151.5H139', 'M150 164.5H139');
vias.push([139, 151.5], [139, 164.5]);
traces.push(`M318 ${fmt(mcuRightY(1))}H323L325 79.5H328`, `M318 ${fmt(mcuRightY(3))}H323L325 92.5H328`);
traces.push('M344 79.5H355', 'M344 92.5H355');
vias.push([355, 79.5], [355, 92.5]);

// Crystal oscillator pair (routed cleanly below header fan-out) + GND via.
traces.push(`M${fmt(mcuTopX(14))} 52V49.8L${fmt(mcuTopX(14) + 2)} 47.8H366`);
traces.push(`M${fmt(mcuTopX(15))} 52L${fmt(mcuTopX(15) + 1.5)} 53.5H366`);
traces.push('M401 53H411');
vias.push([411, 53]);

// Symmetrical corner power/GND header stubs with aligned vias.
for (const k of [0, 1, 22, 23]) {
  traces.push(`M${hdrX(k)} 22V38`, `M${hdrX(k)} 215V200`);
  vias.push([hdrX(k), 38], [hdrX(k), 200]);
}

const yBtnPin = mcuLeftY(9),
  dBtn = yBtnPin - 119;
const yLedPin = mcuRightY(6),
  dLed = 119 - yLedPin;
const orangeTraces = `<path d="M135 119H${fmt(155 - dBtn)}L155 ${fmt(yBtnPin)}H182"/><path d="M318 ${fmt(yLedPin)}H${fmt(356 - dLed)}L356 119H389"/>`;

export const board = `<div class="pcb">
<svg viewBox="0 0 500 244" xmlns="http://www.w3.org/2000/svg" aria-hidden="true">
<defs>
 <linearGradient id="mask" x2=".94" y2="1"><stop stop-color="#18766a"/><stop offset="1" stop-color="#064339"/></linearGradient>
 <linearGradient id="metal"><stop stop-color="#768585"/><stop offset=".22" stop-color="#f7f6ec"/><stop offset=".8" stop-color="#c5cbc6"/><stop offset="1" stop-color="#849591"/></linearGradient>
 <linearGradient id="die" x2=".7" y2=".9"><stop stop-color="#394444"/><stop offset="1" stop-color="#182323"/></linearGradient>
 <g id="mount"><circle r="12" fill="none" stroke="#b9d6bd"/><circle r="9.2" fill="#ca9a47"/><circle r="6" fill="#092e29"/><circle cy="1.5" r="5.2" fill="#e3e5dd"/></g>
 <g id="header"><rect width="364" height="17" rx="3" fill="#0a332e" y="2"/><rect width="364" height="16" fill="#212b2b" rx="2"/>${copies(24, (i) => `<g transform="translate(${9.5 + i * 15},8)"><rect x="-5" y="-5" width="10" height="10" fill="#111a1a"/><rect x="-3" y="-3" width="6" height="6" fill="#dfae55"/><path d="M-3 3v-6h6" fill="none" stroke="#ffe6a3"/></g>`)}</g>
 <g id="legs">${copies(16, (i) => `<rect x="${-49.5 + i * 6.4}" y="-69" width="3.35" height="18" rx="1" fill="url(#metal)"/>`)}</g>
 <g id="cap"><rect width="18" height="9" rx="1.5" fill="url(#metal)"/><rect x="4" width="10" height="9" fill="#b79760"/></g>
 <g id="via"><circle r="2.7" fill="#68a694"/><circle r="1.4" fill="#083e36"/></g>
</defs>
<rect x="1" y="6" width="498" height="237" rx="17" fill="#072f28"/>
<rect x="1" y="1" width="498" height="236" rx="17" fill="url(#mask)" stroke="#083c34" stroke-width="2"/>
<rect x="7" y="7" width="486" height="224" rx="12" fill="none" stroke="#93ccad" opacity=".5"/>
<use href="#mount" x="25" y="25"/><use href="#mount" x="475" y="25"/><use href="#mount" x="25" y="213"/><use href="#mount" x="475" y="213"/>
<g fill="none" stroke="#429c86" stroke-width="1.4" opacity=".82" stroke-linejoin="round" stroke-linecap="round">
${traces.map((d) => `<path d="${d}"/>`).join('')}
</g>
<g stroke="#fbb269" stroke-width="2.8" fill="none" stroke-linejoin="round" stroke-linecap="round">${orangeTraces}</g>
${vias.map(([x, y]) => `<use href="#via" x="${fmt(x)}" y="${fmt(y)}"/>`).join('')}
<use href="#header" x="68" y="14"/><use href="#header" x="68" y="207"/>
<g transform="translate(250,119)">${copies(4, (i) => `<use href="#legs" transform="rotate(${90 * i})"/>`)}
<rect x="-55" y="-53" width="110" height="110" rx="5" fill="#0b1719"/><rect x="-54" y="-55" width="108" height="108" rx="4" fill="url(#die)" stroke="#62706b"/>
<circle cx="-42" cy="-43" r="4" fill="#151f1e"/><g fill="#b5c7bf" text-anchor="middle"><text y="-8" font-size="18" font-weight="700">STM32</text><text y="12" font-size="15">F429ZI</text><text y="31" font-size="10">CORTEX-M4</text></g></g>
<use href="#cap" x="149" y="147"/><use href="#cap" x="149" y="160"/><use href="#cap" x="327" y="75"/><use href="#cap" x="327" y="88"/>
<rect x="365" y="45" width="37" height="16" rx="7" fill="url(#metal)" stroke="#0f302c" stroke-width="3"/>
<rect x="373" y="49" width="21" height="8" rx="4" fill="#9aa7a2"/>
<g fill="#effaeb" font-weight="600" font-size="16" text-anchor="middle"><text x="93" y="70">B1</text><text x="406" y="75">LD1</text><text x="93" y="183">PC13</text><text x="406" y="183">PB0</text></g>
<rect x="379" y="91" width="54" height="56" rx="4" fill="none" stroke="#ccebd1"/>
<rect x="388" y="100" width="36" height="39" rx="3" fill="url(#metal)"/><rect x="387" y="106" width="38" height="26" rx="3" fill="#15302b"/>
<rect class="lens" x="391" y="108" width="30" height="22" rx="3" fill="#88af81"/><rect x="395" y="111" width="22" height="4" rx="2" fill="white" opacity=".46"/>
<g transform="translate(93,119)"><rect x="-43" y="-36" width="86" height="72" rx="4" fill="url(#metal)"/><rect x="-36" y="-36" width="72" height="74" rx="5" fill="#162625"/><rect x="-34" y="-34" width="68" height="67" rx="4" fill="#51625f"/>${copies(4, (i) => `<circle transform="rotate(${i * 90})" cx="-27" cy="-27" r="4" fill="#192f2c"/>`)}</g>
</svg><button type="button" id="b1" aria-label="B1" aria-describedby="hint" disabled></button></div>`;
