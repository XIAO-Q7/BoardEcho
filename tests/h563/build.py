"""Build outside the upstream SDK; no source or linker-script patches."""
import hashlib
import os
from pathlib import Path
import re
import subprocess as sp
import xml.etree.ElementTree as ET

root = Path(__file__).resolve().parents[2]
out = root / 'target/h5'
cube = Path(os.environ.get('CUBE_H5', out / 'Cube')).resolve()
examples = cube / 'Projects/NUCLEO-H563ZI/Examples'
gcc = os.environ.get('CROSS_COMPILE', 'arm-none-eabi-')
flags = ['-mcpu=cortex-m33', '-mthumb', '-mfpu=fpv5-sp-d16', '-mfloat-abi=hard',
         '-O2', '-g', '-ffunction-sections', '-fdata-sections', '-DUSE_HAL_DRIVER', '-DSTM32H563xx']


def build(example):
    usb = example in ('cdc_msc','hid_generic_inout')
    bare = usb or example in ('probe', 'latency', 'bank', 'ether', 'xip', 'links_hal', 'identity', 'rtc_access', 'buses', 'watch', 'rtos', 'stream', 'retain', 'wake', 'deep')
    project = examples / ('GPIO/GPIO_EXTI' if bare else example)
    ide = project / 'STM32CubeIDE'
    work = out / Path(example).name
    work.mkdir(parents=True, exist_ok=True)
    sources = [ide / 'Application/Startup/startup_stm32h563zitx.s']
    if bare:
        sources.append(Path(__file__).with_name('usb_board.c' if usb else example+'.c').resolve())
    else:
        for link in ET.parse(ide / '.project').iter('locationURI'):
            match = re.fullmatch(r'PARENT-(\d+)-PROJECT_LOC/(.*\.c)', link.text or '')
            if match:
                source = (ide.parents[int(match[1]) - 1] / match[2]).resolve()
                if not source.is_relative_to(cube):
                    raise ValueError(source)
                sources.append(source)
    includes = ['-I' + str(project / 'Inc')] + ['-I' + str(cube / 'Drivers' / directory)
                for directory in ['CMSIS/Include', 'CMSIS/Device/ST/STM32H5xx/Include',
                                  'STM32H5xx_HAL_Driver/Inc', 'BSP/STM32H5xx_Nucleo']]
    if example == 'links_hal':
        includes.extend(['-DHAL_ETH_MODULE_ENABLED', '-DHAL_XSPI_MODULE_ENABLED'])
        sources.extend(cube/'Drivers/STM32H5xx_HAL_Driver/Src'/('stm32h5xx_'+unit+'.c')
                       for unit in ['hal', 'hal_eth', 'hal_xspi', 'hal_cortex', 'hal_rcc', 'hal_gpio', 'hal_dma', 'll_dlyb'])
        sources.append(cube/'Drivers/CMSIS/Device/ST/STM32H5xx/Source/Templates/system_stm32h5xx.c')
    if usb:
        tiny = Path(os.environ.get('TINYUSB', out/'tinyusb')).resolve()
        app = tiny/'examples/device'/example/'src'
        includes.extend(['-DCFG_TUSB_MCU=OPT_MCU_STM32H5', '-DBOARD_TUD_MAX_SPEED=OPT_MODE_FULL_SPEED'])
        includes.extend('-I'+str(p) for p in [app, tiny/'src', tiny/'hw'])
        sources.extend(sorted(app.glob('*.c')))
        sources.extend(tiny/'src'/p for p in ['tusb.c','common/tusb_fifo.c','device/usbd.c',
                       'device/usbd_control.c','portable/st/stm32_fsdev/dcd_stm32_fsdev.c'])
        classes = ['hid'] if example=='hid_generic_inout' else ['cdc','msc']
        sources.extend(tiny/'src/class'/k/(k+'_device.c') for k in classes)
    if example == 'rtos':
        kernel = Path(os.environ.get('FREERTOS_KERNEL', out/'FreeRTOS-Kernel')).resolve()
        port = kernel/'portable/GCC/ARM_CM33_NTZ/non_secure'
        includes.extend('-I'+str(p) for p in [kernel/'include', port, Path(__file__).resolve().parent])
        sources.extend(kernel/p for p in ['tasks.c', 'queue.c', 'list.c', 'portable/MemMang/heap_4.c'])
        sources.extend([port/'port.c', port/'portasm.c'])
    objects = []
    for i, source in enumerate(sources):
        obj = str(i) + '.o'
        sp.run([gcc+'gcc', *flags, *includes, '-c', source, '-o', obj], cwd=work, check=True)
        objects.append(obj)
    sp.run([gcc+'gcc', *flags, *objects, '-T', ide/'STM32H563ZITX_FLASH.ld',
            '-Wl,--gc-sections,-Map=app.map', '--specs=nano.specs', '--specs=nosys.specs',
            '-o', 'app.elf'], cwd=work, check=True)
    for fmt, ext in [('binary', 'bin'), ('ihex', 'hex')]:
        sp.run([gcc+'objcopy', '-O', fmt, 'app.elf', 'app.'+ext], cwd=work, check=True)
    print(example, hashlib.sha256((work/'app.bin').read_bytes()).hexdigest())


def dma_probes():
    here = Path(__file__).resolve().parent
    for name, cpu in [('F429', 'm4'), ('U585', 'm33'), ('H563', 'm33')]:
        work = out / ('dma-' + name)
        work.mkdir(parents=True, exist_ok=True)
        sp.run([gcc+'gcc', '-mcpu=cortex-'+cpu, '-mthumb', '-ffreestanding', '-nostdlib',
                '-O2', '-D'+name, '-T', here/'dma.ld', '-Wl,--build-id=none',
                here/'dma-probe.c', '-o', 'app.elf'], cwd=work, check=True)
        sp.run([gcc+'objcopy', '-O', 'binary', 'app.elf', 'app.bin'], cwd=work, check=True)
        print(work.name, hashlib.sha256((work/'app.bin').read_bytes()).hexdigest())


if __name__ == '__main__':
    dma_probes()
    for case in ['probe', 'latency', 'bank', 'ether', 'xip', 'links_hal', 'identity', 'rtc_access', 'buses', 'watch', 'rtos', 'stream', 'retain', 'wake', 'deep', 'cdc_msc', 'hid_generic_inout', 'GPIO/GPIO_EXTI', 'GPIO/GPIO_IOToggle', 'RCC/RCC_ClockConfig',
                 'DMA/DMA_FLASHToRAM', 'UART/UART_TwoBoards_ComPolling',
                 'DMA/DMA_LinkedList', 'UART/UART_TwoBoards_ComDMAlinkedlist',
                 'TIM/TIM_PWMOutput', 'TIM/TIM_InputCapture', 'SPI/SPI_FullDuplex_ComIT_Master',
                 'SPI/SPI_FullDuplex_ComIT_Slave',
                 'I2C/I2C_TwoBoards_ComPolling', 'I2C/I2C_TwoBoards_ComDMA',
                 'CRC/CRC_UserDefinedPolynomial', 'IWDG/IWDG_Reset',
                 'ADC/ADC_AnalogWatchdog', 'ADC/ADC_SingleConversion_TriggerSW_DMA',
                 'DAC/DAC_SimpleConversion', 'DAC/DAC_SignalsGeneration',
                 'FLASH/FLASH_EraseProgram', 'RTC/RTC_LSI', 'RTC/RTC_Alarm',
                 'LPTIM/LPTIM_PWM_LSE', 'PWR/PWR_SLEEP', 'FDCAN/FDCAN_Loopback',
                 'RNG/RNG_MultiRNG', 'CORDIC/CORDIC_Sin_DMA', 'FMAC/FMAC_IIR_PollingToDMA',
                 'DTS/DTS_GetTemperature', 'RAMCFG/RAMCFG_WriteProtection',
                 'RCC/RCC_CRS_Synchronization_Polling','RCC/RCC_CRS_Synchronization_IT']:
        build(case)
