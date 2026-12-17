import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

export async function checkIcicleFixedToFP() {
  const source = await readFile(
    new URL('../tools/icicle-emu/icicle-cpu/src/exec/helpers.rs', import.meta.url),
    'utf8',
  );
  assert.equal(source.includes('"FixedToFP"'), false, 'Icicle must not register its own FixedToFP');
  assert.equal(source.includes('fpu_fixed_to_fp'), false, 'Remove the Icicle implementation and its tests');
}

export function exerciseBoardEchoFixedToFP(kernel) {
  const image = Buffer.alloc(0x144);
  image.writeUInt32LE(0x20004000, 0); // MSP
  image.writeUInt32LE(0x08000101, 4); // Thumb reset vector
  // Thumb firmware at 0x08000100 (assembled for Cortex-M4).
  const code = [
    '0e484ff470010160bff34f8fbff36f8f', // Enable CP10/CP11 (CPACR), DSB; ISB.
    '0020e1ee100a', // MOVS r0,#0; VMSR FPSCR,r0.
    '4ff0004000ee100abaeec00a10ee102a', // s0=0x80000000; VCVT.F32.S32 s0,s0,#32; VMOV r2,s0.
    '064800ee100abaeeef0a10ee103a', // s0=0x01000001; VCVT.F32.S32 s0,s0,#1; VMOV r3,s0.
    'f1ee104afee7000088ed00e001000001', // VMRS r4,FPSCR; B .; literal pool.
  ];
  Buffer.from(code.join(''), 'hex').copy(image, 0x100);
  kernel.call('load', {
    target: 'stm32f429zi',
    use_reference_board: true,
    firmware_base64: image.toString('base64'),
  });
  kernel.call('resume');
  kernel.call('step_slice', { instructions: 32 });
  const { r2, r3, r4, pc } = kernel.call('inspect', { kind: 'registers' });
  assert.equal(r2, 0xbf000000, 'fbits=32: -2^31 / 2^32 = -0.5');
  assert.equal(r3, 0x4b000000, 'round the halfway value 8,388,608.5 to even');
  assert.equal(r4, 1 << 4, 'BoardEcho SoftFloat must set FPSCR.IXC on the halfway conversion');
  assert.equal(pc, 0x08000138, 'firmware reached the final loop');
}

if (import.meta.main) await checkIcicleFixedToFP();
