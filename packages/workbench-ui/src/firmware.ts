// Only use unambiguous file evidence here. Memory maps, vectors, section bounds,
// and whether the image actually boots remain the kernel's responsibility.
export function checkFirmware(bytes: Uint8Array, name: string, xtensa: boolean, flashBoot = false) {
  if (!bytes.length) throw Error('Empty image. Select the compiled firmware file.');
  if (flashBoot) return;
  const elf = bytes[0] === 0x7f && bytes[1] === 69 && bytes[2] === 76 && bytes[3] === 70;
  if (elf || /\.elf$/i.test(name) || xtensa) {
    if (!elf || bytes.length < 52 || bytes[4] !== 1 || bytes[5] !== 1)
      throw Error('Expected a little-endian ELF32 image. Check the build output and selected boot mode.');
    const machine = bytes[18] | (bytes[19] << 8);
    const arch = (id: number) => (id === 40 ? 'Arm' : id === 94 ? 'Xtensa' : `machine ${id}`);
    const expected = xtensa ? 94 : 40;
    if (machine !== expected)
      throw Error(
        `${arch(machine)} image; this board expects ${arch(expected)}. Select the matching target or rebuild.`,
      );
  } else if (
    /\.hex$/i.test(name) &&
    !new TextDecoder().decode(bytes.subarray(0, 128)).trimStart().startsWith(':')
  ) {
    throw Error('Expected Intel HEX records starting with a colon. Check the file format.');
  } else if (/\.bin$/i.test(name) && bytes.length < 8) {
    throw Error('BIN is too short for an Arm vector table. Check the image and BIN address.');
  }
}

export function firmwareError(name: string, target: string, cause: unknown) {
  const detail = cause instanceof Error ? cause.message : String(cause);
  const hint = /vector|stack|load.addr|flash range/i.test(detail)
    ? ' Check the vector table and BIN load address.'
    : /section|segment|outside|out of range/i.test(detail)
      ? ' Compare the linker memory map with this board.'
      : '';
  return new Error(`Cannot load ${name} on ${target}: ${detail}${hint}`);
}
