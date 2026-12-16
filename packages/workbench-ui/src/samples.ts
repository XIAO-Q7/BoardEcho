import type { Target } from '@boardecho/protocol';

export interface BuiltinSample {
  id: string;
  target: Target;
  label: string;
  toolchain: 'arm-none-eabi-gcc' | 'xtensa-esp32s3-elf-gcc';
  hasCircuit: boolean;
  bootMode?: 'ram_elf' | 'ram_download';
  hint: string;
}

export const BUILTIN_SAMPLES: readonly BuiltinSample[] = [
  /* STM32F429ZI */
  {
    id: 'f429-button-led-uart',
    target: 'stm32f429zi',
    label: 'Button / LED / UART',
    toolchain: 'arm-none-eabi-gcc',
    hasCircuit: false,
    hint: 'Button demo: click Run, then hold B1 to light LD1. Release to turn it off.',
  },
  {
    id: 'f429-noop',
    target: 'stm32f429zi',
    label: 'No-op control',
    toolchain: 'arm-none-eabi-gcc',
    hasCircuit: false,
    hint: 'Negative control: executes NOP forever without driving LEDs or UART.',
  },
  {
    id: 'f429-st7789-dashboard',
    target: 'stm32f429zi',
    label: 'ST7789 Dashboard (SPI1)',
    toolchain: 'arm-none-eabi-gcc',
    hasCircuit: true,
    hint: 'ST7789 Dashboard: click Run, toggle SW1 for rainbow palette, and hold B1 for alert boost.',
  },
  {
    id: 'f429-snake',
    target: 'stm32f429zi',
    label: 'Snake · ST7789 + Gamepad',
    toolchain: 'arm-none-eabi-gcc',
    hasCircuit: true,
    hint: 'Snake: Run at 1×, then use Gamepad. Space starts, pauses or retries. Steer with arrows, WASD or the wired buttons.',
  },
  {
    id: 'f429-ws2812-matrix',
    target: 'stm32f429zi',
    label: 'WS2812B 8×8 Matrix',
    toolchain: 'arm-none-eabi-gcc',
    hasCircuit: true,
    hint: 'WS2812B 8×8 Matrix: click Run, toggle SW1 for Diamond Wave, and hold B1 for ripple burst.',
  },
  {
    id: 'f429-imu-tilt-display',
    target: 'stm32f429zi',
    label: '3D MPU-9250 IMU + Horizon',
    toolchain: 'arm-none-eabi-gcc',
    hasCircuit: true,
    hint: '3D IMU + Horizon: click Run, then drag the 3D IMU card or adjust Gravity, Linear Accel, and Gyro sliders.',
  },
  {
    id: 'f429-freertos-multitask',
    target: 'stm32f429zi',
    label: 'FreeRTOS 3-Task Demo (MIT)',
    toolchain: 'arm-none-eabi-gcc',
    hasCircuit: true,
    hint: 'FreeRTOS V11.3.1 (MIT): click Run to watch 3 static tasks drive LD1, ST7789, and USART1 (send "b" to toggle LD2).',
  },
  {
    id: 'f429-diagnostics-lab',
    target: 'stm32f429zi',
    label: 'White-Box Diagnostics Lab',
    toolchain: 'arm-none-eabi-gcc',
    hasCircuit: true,
    hint: 'Diagnostics Lab: click Run, toggle SW1 for 4-state GPIO contention, hold B1 for FPU 0/0 NaN, or send c/f/h on UART.',
  },

  /* STM32U585CI */
  {
    id: 'u585-button-led-uart',
    target: 'stm32u585ci',
    label: 'Button / LED / UART',
    toolchain: 'arm-none-eabi-gcc',
    hasCircuit: false,
    hint: 'Button demo: click Run, then hold KEY to light the LED. Release to turn it off.',
  },
  {
    id: 'u585-st7789-spi-dma',
    target: 'stm32u585ci',
    label: 'ST7789 SPI1 + GPDMA1',
    toolchain: 'arm-none-eabi-gcc',
    hasCircuit: true,
    hint: 'U585 SPI1+GPDMA1: click Run to stream DMA scanlines to ST7789, and hold KEY to switch pattern.',
  },

  /* ESP32-S3 (ROM-free RAM ELF) */
  {
    id: 'esp32s3-ram-gpio-uart',
    target: 'esp32s3',
    label: 'RAM-ELF GPIO & Console',
    toolchain: 'xtensa-esp32s3-elf-gcc',
    hasCircuit: true,
    bootMode: 'ram_download',
    hint: 'ESP32-S3 RAM ELF: click Run, toggle SW1 for cyan LED2, hold BTN for green LED1, and inspect UART for USB-Serial logs.',
  },
  {
    id: 'esp32s3-ram-st7789-bars',
    target: 'esp32s3',
    label: 'RAM-ELF SPI2 → ST7789 Bars',
    toolchain: 'xtensa-esp32s3-elf-gcc',
    hasCircuit: true,
    bootMode: 'ram_download',
    hint: 'ESP32-S3 SPI2 → ST7789: click Run to stream 64×48 color bars via GPSPI2 FIFO, and hold BTN for gradient mode.',
  },
  {
    id: 'esp32s3-ram-heartbeat',
    target: 'esp32s3',
    label: 'RAM-ELF Long-run Heartbeat',
    toolchain: 'xtensa-esp32s3-elf-gcc',
    hasCircuit: true,
    bootMode: 'ram_download',
    hint: 'The ELF counts 160 million cycles per report. At the 40 MHz download clock each uptime step takes four simulated seconds. Hold BTN to light LED2.',
  },
];

export function samplesForTarget(target: Target): BuiltinSample[] {
  return BUILTIN_SAMPLES.filter((s) => s.target === target);
}

export function defaultSampleForTarget(target: Target): BuiltinSample | undefined {
  return BUILTIN_SAMPLES.find((s) => s.target === target);
}

export function findSample(id: string): BuiltinSample | undefined {
  return BUILTIN_SAMPLES.find((s) => s.id === id);
}
