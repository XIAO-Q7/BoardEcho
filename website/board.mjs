// A front-panel illustration, not a mechanical drawing. The LED and the switch
// are separate layers so their only connection is through the simulated MCU.
const copies = (count, draw) => Array.from({ length: count }, (_, i) => draw(i)).join('');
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
<g fill="none" stroke="#409580" stroke-width="1.3" opacity=".8" stroke-linejoin="round">
${copies(6, (i) => `<path d="M${189 + i * 8} 26v12l-12 12h${-28 + i * 2}l-12 12v${8 + i * 6}l23 23h35M${313 + i * 9} 214v-11l12-12h${9 + i * 2}l12-12v-${7 + i * 6}l-26-26h-25"/>`)}
${copies(4, (i) => `<path d="M${80 + i * 12} 25v${20 + i * 5}l20 20h11l18 18v17M${420 - i * 12} 215v-${20 + i * 5}l-20-20h-12l-19-19v-15M${270 + i * 9} 67v-19l16-16h${60 + i * 11}l10-10"/>`)}
<path d="M47 215v-44l-13-13V92l15-15V37M51 215v-41l-12-12V94l15-15V37M450 194v-31l19-19V97l-24-24V23M445 194v-32l18-18V97l-23-23V19M200 158h-65l-27 27H23M207 166h-72l-25 25H34M225 163v27l-23 22M234 163v28l-19 20M242 163v30l-16 18M250 163v31l-15 18"/>
</g>
<g stroke="#fbb269" stroke-width="2.8" fill="none"><path d="M96 118h46l13 13h46"/><path d="M305 108h33l11 11h59"/></g>
${[
  [52, 56],
  [57, 182],
  [149, 178],
  [153, 81],
  [324, 60],
  [331, 68],
  [378, 74],
  [354, 153],
  [442, 152],
  [451, 90],
  [131, 46],
  [193, 188],
  [285, 186],
  [293, 186],
]
  .map(([x, y]) => `<use href="#via" x="${x}" y="${y}"/>`)
  .join('')}
<use href="#header" x="68" y="14"/><use href="#header" x="68" y="207"/>
<g transform="translate(250,119)">${copies(4, (i) => `<use href="#legs" transform="rotate(${90 * i})"/>`)}
<rect x="-55" y="-53" width="110" height="110" rx="5" fill="#0b1719"/><rect x="-54" y="-55" width="108" height="108" rx="4" fill="url(#die)" stroke="#62706b"/>
<circle cx="-42" cy="-43" r="4" fill="#151f1e"/><g fill="#b5c7bf" text-anchor="middle"><text y="-8" font-size="18" font-weight="700">STM32</text><text y="12" font-size="15">F429ZI</text><text y="31" font-size="10">CORTEX-M4</text></g></g>
<use href="#cap" x="149" y="147"/><use href="#cap" x="149" y="160"/><use href="#cap" x="327" y="75"/><use href="#cap" x="327" y="88"/>
<rect x="365" y="45" width="37" height="16" rx="7" fill="url(#metal)" stroke="#0f302c" stroke-width="3"/>
<rect x="373" y="49" width="21" height="8" rx="4" fill="#9aa7a2"/>
<g fill="#effaeb" font-weight="600" font-size="16" text-anchor="middle"><text x="93" y="70">B1</text><text x="406" y="70">LD1</text><text x="93" y="183">PC13</text><text x="406" y="183">PB0</text></g>
<rect x="379" y="91" width="54" height="56" rx="4" fill="none" stroke="#ccebd1"/>
<rect x="388" y="100" width="36" height="39" rx="3" fill="url(#metal)"/><rect x="387" y="106" width="38" height="26" rx="3" fill="#15302b"/>
<rect class="lens" x="391" y="108" width="30" height="22" rx="3" fill="#88af81"/><rect x="395" y="111" width="22" height="4" rx="2" fill="white" opacity=".46"/>
<g transform="translate(93,119)"><rect x="-43" y="-36" width="86" height="72" rx="4" fill="url(#metal)"/><rect x="-36" y="-36" width="72" height="74" rx="5" fill="#162625"/><rect x="-34" y="-34" width="68" height="67" rx="4" fill="#51625f"/>${copies(4, (i) => `<circle transform="rotate(${i * 90})" cx="-27" cy="-27" r="4" fill="#192f2c"/>`)}</g>
</svg><button type="button" id="b1" aria-label="B1" aria-describedby="hint" disabled></button></div>`;
