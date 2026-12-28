"""Produce a local fact index, NOT a generated peripheral implementation.

Use the SDK from build.py. Put the separately licensed SVD and ST pin data
in target/h5 as described in docs/stm32h563zi.md. No upstream text is shipped.
"""
import hashlib
import json
import re
import subprocess
import xml.etree.ElementTree as ET
from build import cube, examples, flags, gcc, out


def verified(name, digest):
    data = (out / name).read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f'Unexpected revision: {name}')
    return ET.fromstring(data)


svd = verified('STM32H563.svd', '660c263a6f4dd818d39faecb35e6eb55cd4c56ff1451462953285c4a18b31c82')
pins = verified('pins.xml', 'ae05cd73463d96df790ae2e6252dc4d3298255fe7f4fd646e50571b72cd6e4ac')
af = verified('af.xml', 'fb35dd3476759d219c91ae94e2acdd3bc507ccc66f22d960ceeeae880e698bd0')
if pins.get('RefName') != 'STM32H563ZITx' or pins.get('Package') != 'LQFP144':
    raise ValueError('Wrong device or package')

# Follow the actual preprocessor guards (the raw H5 HAL also lists SAES, etc.).
device = cube / 'Drivers/CMSIS/Device/ST/STM32H5xx/Include'
inc = [device, cube / 'Drivers/CMSIS/Include', cube / 'Drivers/STM32H5xx_HAL_Driver/Inc',
       examples / 'GPIO/GPIO_EXTI/Inc']
macros = subprocess.check_output([gcc+'gcc', *flags, *['-I'+str(d) for d in inc],
                                  '-include', 'stm32h5xx_hal.h', '-E', '-dM', '-x', 'c', '-'],
                                 input='', text=True)
dma = {key: int(value) for key, value in re.findall(
    r'^#define (GPDMA[12]_REQUEST_\w+)\s+(\d+)U\b', macros, re.M)}
header = (device / 'stm32h563xx.h').read_text()
irq = {name: int(num) for name, num in re.findall(r'^\s*(\w+)_IRQn\s*=\s*(\d+)', header, re.M)}

peripherals = {p.findtext('name'): p for p in svd.findall('peripherals/peripheral')}
windows = {}
layouts = {}
for name, p in peripherals.items():
    layout = p.get('derivedFrom', name)
    source = peripherals[layout]
    if source.get('derivedFrom') or source.findall('registers/cluster'):
        raise ValueError(f'Unresolved layout: {name}')
    windows[name] = dict(base=int(p.findtext('baseAddress') or '', 0), layout=layout,
                         blocks=[(int(b.findtext('offset') or '', 0), int(b.findtext('size') or '', 0))
                                 for b in source.findall('addressBlock')])
    if layout in layouts:
        continue
    registers = []
    for reg in source.findall('registers/register'):
        if reg.get('derivedFrom') or reg.find('dim') is not None:
            raise ValueError(reg.findtext('name'))
        fields = [{tag: field.findtext(tag) for tag in ('name', 'bitOffset', 'bitWidth', 'access',
                   'modifiedWriteValues', 'readAction')} for field in reg.findall('fields/field')]
        row = {tag: reg.findtext(tag) for tag in ('name', 'addressOffset', 'size', 'access',
               'resetValue', 'resetMask', 'modifiedWriteValues', 'readAction')}
        registers.append(dict(row, fields=fields))
    layouts[layout] = registers


def pad(label):
    return re.split(r'[-(]', label)[0]


modes = {}
for gpio in af.findall('{*}GPIO_Pin'):
    for sig in gpio.findall('{*}PinSignal'):
        for val in sig.findall('{*}SpecificParameter[@Name="GPIO_AF"]/{*}PossibleValue'):
            match = re.match(r'GPIO_AF(\d+)_', val.text or '')
            if match:
                modes.setdefault((pad(gpio.get('Name')), sig.get('Name')), set()).add(int(match[1]))
package = {}
for pin in pins.findall('{*}Pin'):
    name = pad(pin.get('Name'))
    signals = {sig.get('Name'): sorted(modes.get((name, sig.get('Name')), ()))
               for sig in pin.findall('{*}Signal')}
    package[pin.get('Position')] = dict(name=pin.get('Name'), signals=signals)

assert len(package) == 144 and package['77']['signals']['USART3_TX'] == [7]
assert windows['RCC']['base'] == 0x44020c00 and irq['EXTI13'] == 24
assert dma['GPDMA1_REQUEST_USART3_RX'] == 25 and dma['GPDMA2_REQUEST_USART3_TX'] == 26
assert not any('SAES' in key for key in dma)
index = dict(package=package, dma=dma, irq=irq, windows=windows, layouts=layouts,
             cube_versions={p.get('InstanceName'): p.get('Version') for p in pins.findall('{*}IP')})
(out / 'inventory.json').write_text(json.dumps(index, indent=2, sort_keys=True)+'\n')
print({key: len(value) for key, value in index.items()})
