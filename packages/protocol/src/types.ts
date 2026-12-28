/** Public JSON ABI, protocol version 1. Addresses may use hexadecimal notation on input. */
export type BuiltInTarget = 'stm32f429zi' | 'stm32u585ci' | 'stm32h563zi' | 'esp32s3';
export type Target = string;
export type Address = string | number;
export type Scalar = string | number | boolean;
export type SpeedTarget = number | 'max';
export type PartType = string;
export type BuiltInPartType =
  'led' | 'button' | 'switch' | 'ws2812' | 'st7789' | 'mpu9250' | 'lan8742a' | 'signal_generator';
export interface BoardPart {
  id: string;
  type?: PartType | 'lan8742a';
  params?: Record<string, Scalar>;
  locked?: boolean;
  remove?: boolean;
}
export interface BoardNet {
  pins: string[];
  pull?: 'none' | 'up' | 'down';
  locked?: boolean;
}
export interface CircuitDelta {
  use_reference_board?: boolean;
  parts?: BoardPart[];
  nets?: BoardNet[];
}
export interface Board extends CircuitDelta {
  parts: BoardPart[];
  nets: BoardNet[];
}
/** Optional physical KeyboardEvent.code for a canvas button. Not a GPIO or kernel parameter. */
export type Layout = Record<string, { x: number; y: number; key?: string }>;
export interface CircuitDocument {
  target: Target;
  board: Board;
  layout: Layout;
}
export interface PinMeta {
  adc?: boolean;
  id: string;
  label: string;
  port: string;
  index: number;
  af: { af: number; component: string; signal: string }[];
}
export interface RegisterChipRequest {
  toml: string;
  source_name?: string;
  save_to_workspace?: boolean;
}
export interface RegisterChipResponse {
  ok: true;
  board: BoardMeta;
  recipe_sha256: string;
}
export interface BoardMeta {
  family?: 'stm32' | 'esp32s3';
  arch?: 'arm' | 'xtensa';
  flash_profile?: string;
  psram_profile?: string;
  psram_profiles?: string[];
  psram_size?: number;
  openeth?: boolean;
  openeth_mac?: string | null;
  execution_mode?: Esp32S3ExecutionMode;
  dynamic?: boolean;
  extends?: string;
  recipe_sha256?: string;
  id: Target;
  name: string;
  mcu: string;
  flash_base: number;
  flash_size: number;
  ram_base: number;
  ram_size: number;
  default_load_addr: string;
  pins: PinMeta[];
  reference_board: Board;
  uarts: string[];
}
export interface BoardPackResponse {
  ok: true;
  id: string;
  name: string;
  chip: Target;
  board: Board;
  recipe_sha256: string;
}
type BoardIdentity = { id?: string | number; chip?: string; family?: string; extends?: string };
export function isEsp32S3Board(
  boardOrId: BoardIdentity | string | undefined,
  boards?: readonly BoardIdentity[],
): boolean {
  const id = typeof boardOrId === 'string' ? boardOrId : (boardOrId?.chip ?? boardOrId?.id);
  const board = typeof boardOrId === 'string' ? boards?.find((b) => b.id === id) : boardOrId;
  return id === 'esp32s3' || board?.family === 'esp32s3' || board?.extends === 'esp32s3';
}
export interface PartControlSchema {
  kind: 'button' | 'toggle' | 'slider';
  key: string;
  label: string;
  min?: number;
  max?: number;
  step?: number;
  unit?: string;
  default?: Scalar;
}
export type PartRegistration = { ok: true; part: PartSchema };
export interface PartSchema {
  display_name?: string;
  widget?: 'indicator' | 'button' | 'switch' | 'pixel_matrix' | 'framebuffer' | 'telemetry' | 'imu3d';
  dynamic?: boolean;
  presets?: { name: string; params: Record<string, Scalar> }[];
  controls?: PartControlSchema[];
  type: PartType;
  pins: {
    name: string;
    kind?: 'digital' | 'analog' | 'serial';
    direction: 'input' | 'output' | 'bidirectional' | 'power';
  }[];
  params: Record<
    string,
    {
      type: 'string' | 'integer' | 'boolean';
      default: Scalar;
      label?: string;
      description?: string;
      min?: number;
      max?: number;
      step?: number;
      options?: string[];
      group?: string;
    }
  >;
}
export interface DescribeResponse {
  boards: BoardMeta[];
  features: Record<string, boolean>;
  kernel_version: string;
  protocol_version: 1;
  part_catalog: PartSchema[];
  bundledParts?: Record<string, string>;
}
export interface ValidateBoardResponse {
  ok: boolean;
  errors: string[];
  merged_board: Board | null;
}
export type Esp32S3ExecutionMode = 'scalar' | 'bounded_batch' | 'fast' | 'relaxed';
export interface Esp32S3LoadOptions {
  flash_profile?: string;
  psram_profile?: string;
  execution_mode?: Esp32S3ExecutionMode;
  openeth?: boolean;
  openeth_mac?: string;
}
export interface Esp32S3Settings {
  executionMode: Esp32S3ExecutionMode;
  openeth: boolean;
}
type S3Medium = { path: string } | { base64: string };
export interface LoadRequest extends Esp32S3LoadOptions {
  boot_mode?: 'ram_elf' | 'ram_download' | 'flash_boot';
  elf?: S3Medium;
  rom?: S3Medium;
  flash?: S3Medium;
  target: Target;
  board?: CircuitDelta;
  use_reference_board?: boolean;
  firmware_path?: string;
  firmware_base64?: string;
  load_addr?: Address;
  single_step_mode?: boolean;
  strict_spi?: boolean;
  strict_pins?: boolean;
  batch_size?: number;
}
export type LoadResponse =
  | ArmLoadResponse
  | {
      target: Target;
      family?: 'esp32s3';
      execution_mode?: Esp32S3ExecutionMode;
      elf_sha256?: string | null;
      nor_sha256?: string | null;
      rom_sha256?: string | null;
      wiring_sha256?: string;
      flash_profile?: string | null;
      flash_size?: number;
      nor_capacity?: number;
      psram_capacity?: number;
      psram_size?: number;
      psram_profile?: string;
      generation: number;
      board: string | Board;
      openeth?: boolean;
      boot_mode: 'ram_elf' | 'ram_download' | 'flash_boot';
    };
interface ArmLoadResponse {
  target: Target;
  firmware_sha256?: string;
  generation: number;
  format: 'elf' | 'hex' | 'bin';
  load_addr: number;
  entry_pc: number;
  symbol_count: number;
  board: Board;
  uarts: string[];
}
export interface PartRuntimeView {
  type: PartType | 'lan8742a';
  view: Record<string, Scalar>;
}
export interface UartTxChunk {
  component: string;
  text: string;
  hex: string;
}
export interface Diagnostic {
  kind: string;
  detail?: string;
  source?: string;
  first_position?: number;
  last_position?: number;
  occurrences?: number;
  continuation_rule?: string;
}
export type StopReason =
  | null
  | string
  | {
      kind:
        | 'Idle'
        | 'InstructionBudget'
        | 'LogicalBudget'
        | 'EventBudget'
        | 'Cancelled'
        | 'Breakpoint'
        | 'NoProgress';
    }
  | { kind: 'Watchpoint'; address: number; watch_kind: string }
  | {
      kind: 'DiagnosticPause' | 'DiagnosticStop';
      trap: { kind: string; action: string; position: number; occurrences: number; detail: string };
    }
  | { kind: 'ExecutionError'; message: string };
export interface SoftWarning extends Diagnostic {
  detail: string;
  source: string;
  first_position: number;
  last_position: number;
  occurrences: number;
  continuation_rule: string;
}
export interface FpDiagnostic extends Diagnostic {
  op: string;
  pc: number;
  icount: number;
  a: number;
  b: number | null;
  c: number | null;
  size: number;
  result: number;
  int_result: number | null;
}
export interface StopEvidence {
  summary: string;
  diagnostic: { cause: string; access?: string; core_id: number; pc: number; cycle: number; quanta: number };
  reset?: { kind: 'reset'; cause: number; mask: number };
}
export interface StateSnapshot {
  /** Cortex-M fault sites, including faults handled by the firmware. */
  fault_count?: number;
  wiring_pending?: boolean;
  stop_evidence?: StopEvidence;
  state: 'Empty' | 'Ready' | 'Running' | 'Paused' | 'Finished' | 'Failed' | 'Closed';
  generation: number;
  executed: number;
  position: number;
  simulated_seconds: number;
  pc: number;
  stop_reason: StopReason;
  gdb_running: boolean;
  target_speed?: SpeedTarget;
  actual_speed?: number;
  ips?: number;
  parts: Record<string, PartRuntimeView>;
  uart_tx: UartTxChunk[];
  ethernet_tx?: { component: string; position: number; hex: string }[];
  usb_in?: { component: string; endpoint: number; position: number; hex: string }[];
  diagnostics: FpDiagnostic[];
  soft_warnings: SoftWarning[];
}
export type Input =
  | { kind: 'ethernet'; component: string; hex: string; fault?: 'none' | 'crc' | 'rx_er' }
  | {
      kind: 'usb_host';
      component: string;
      transaction: 'reset' | 'setup' | 'out' | 'in' | 'sof';
      number?: number;
      endpoint?: number;
      data?: number[];
      generation?: number;
    }
  | { kind: 'part_input'; part: string; key: string; value?: Scalar }
  | { kind: 'press' | 'switch' | 'toggle_switch'; part: string; value?: boolean }
  | {
      kind: 'uart_rx';
      component: string;
      text?: string;
      hex?: string;
      timing?: 'frame' | 'burst';
      generation?: number;
    };
export type Receipt =
  | { accepted_position: number; sequence: number }
  | { cycle: number; quanta: number; phase: string; next_core: number | null; sequence: number };
export type TranscriptEvent =
  | { kind: 'part'; part: string; action: 'custom'; value: { key: string; value: Scalar } }
  | { kind: 'part'; part: string; action: 'press' | 'set' | 'link'; value: boolean }
  | { kind: 'part'; part: string; action: 'toggle'; value: null }
  | { kind: 'usart_byte'; component: string; byte: number; flags: number }
  | { kind: 'pin'; pin: string; drive: 'high' | 'low' | 'hiz' }
  | { kind: 'voltage'; pin: string; volts: number | null }
  | {
      kind: 'can_frame';
      component: string;
      id: number;
      extended: boolean;
      rtr: boolean;
      dlc: number;
      data: number[];
    }
  | {
      kind: 'can_fd_frame';
      component: string;
      id: number;
      extended: boolean;
      brs: boolean;
      esi: boolean;
      dlc: number;
      data: number[];
    }
  | { kind: 'ethernet'; component: string; hex: string; fault?: 'none' | 'crc' | 'rx_er' }
  | {
      kind: 'usb_host';
      component: string;
      op: 'reset' | 'setup' | 'out' | 'in' | 'sof';
      number?: number;
      endpoint?: number;
      data?: number[];
    }
  | { kind: 'serial_fault'; component: string; fault: string };
export interface TranscriptBundle {
  part_modules?: Record<string, string>;
  recipe_sha256?: string | null;
  format_version: 1;
  target: Target;
  board: Board;
  firmware_sha256: string;
  inputs: { position: number; seq: number; event: TranscriptEvent }[];
}
export type InspectRegisters = Record<
  | `r${0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15}`
  | 'sp'
  | 'lr'
  | 'pc'
  | 'xpsr'
  | 'msp'
  | 'psp'
  | 'msplim'
  | 'psplim'
  | 'basepri'
  | 'primask'
  | 'control'
  | 'faultmask',
  number
>;
export type InspectPeek = { addr: number; value: number }[];
export type InspectRam = { hex: string };
export type MemorySpace = 'cpu' | 'nor' | 'psram' | 'registers';
export interface FlashUnit {
  bank: number | null;
  number: number;
  offset: number;
  size: number;
  blank: boolean;
  changed: boolean;
  protected: boolean;
  activity: 'program' | 'erase' | 'erase + program' | 'staging' | null;
}
export interface FlashPartition {
  label: string;
  kind: number;
  subtype: number;
  offset: number;
  size: number;
  flags: number;
}
export type FlashPoint = Pick<StateSnapshot, 'generation' | 'position'>;
export interface FlashMedia {
  format: 'twinbench.flash';
  version: 1;
  identity: { target: Target; firmware_sha256: string; capacity: number };
  sha256: string;
  pages: { offset: number; data: string }[];
}
export type FlashChange =
  | { action: 'restore'; media: FlashMedia }
  | { action: 'erase'; offset: number }
  | { action: 'reflash' | 'factory' };
export interface FlashMap {
  model: 'f4' | 'u5' | 'h5' | 'nor';
  base: number;
  capacity: number;
  locked: boolean;
  units: FlashUnit[];
  partitions: {
    offset: number;
    status: 'missing' | 'invalid' | 'verified' | 'unchecked' | 'bad_checksum';
    entries: FlashPartition[];
  } | null;
}
export type InspectSymbols = { name: string; addr: number; size: number }[];
export interface FaultRecord {
  sequence: number;
  position: number;
  seconds: number;
  cause: number;
  target: number;
  flags: number;
  cfsr: number;
  hfsr: number;
  mmfar: number | null;
  bfar: number | null;
  mpu_interval: [number, number] | null;
  registers: Omit<InspectRegisters, 'r13' | 'r14' | 'r15'>;
  symbol: string;
  source: { file: string; line: number } | null;
}
export interface FaultHistory {
  generation: number;
  position: number;
  total: number;
  dropped: number;
  events: FaultRecord[];
}
export interface SerialPortStatus {
  component: string;
  model: string;
  clock: boolean;
  enabled: boolean;
  te: boolean;
  re: boolean;
  half_duplex: boolean;
  baud: number | null;
  format: string | null;
  tx: number;
  rx: number;
  overruns: number;
  /** Null: no line model. Empty array: no GPIO currently selects this port. */
  routes: { pin: string; af: number; direction: 'TX' | 'RX'; level: string }[] | null;
  status: number;
  brr: number;
  cr1: number;
  cr2: number;
  cr3: number;
  presc: number;
  bit_cycles: number;
  /** Absent on older bridges. Null when no supported receiver timing is available. */
  rx_frame_cycles?: number | null;
}
export interface SerialStatus {
  generation: number;
  position: number;
  clock_hz: number;
  ports: SerialPortStatus[];
}
export type InspectRequest =
  | { kind: 'fault_history'; generation: number }
  | { kind: 'uart_status'; generation: number }
  | { kind: 'flash_map'; generation: number; position: number; table_offset?: number }
  | {
      kind: 'memory';
      space: MemorySpace;
      addr: number;
      len: number;
      core_id: number;
      generation: number;
      position: number;
    }
  | { kind: 'core_registers'; core_id: number }
  | { kind: 'registers' }
  | { kind: 'peek'; addresses: { addr: Address; width?: 1 | 2 | 4 }[] }
  | { kind: 'ram'; addr: Address; len?: number }
  | { kind: 'symbols'; query?: string; limit?: number; offset?: number }
  | { kind: 'irqs' }
  | { kind: 'pin_levels'; pins: string[] };
export type InspectIrqs = {
  irq: number;
  enabled: boolean;
  pending: boolean;
  active: boolean;
  source_level: boolean;
  priority: number;
}[];
export type InspectPinLevels = Record<string, 'high' | 'low' | 'floating' | 'conflict'>;
export interface Inspections {
  fault_history: FaultHistory;
  uart_status: SerialStatus;
  flash_map: FlashMap;
  core_registers: { core: { cursor: { cycle: number } }; registers: Record<string, number> };
  registers: InspectRegisters;
  peek: InspectPeek;
  ram: InspectRam;
  memory: InspectRam;
  symbols: InspectSymbols;
  irqs: InspectIrqs;
  pin_levels: InspectPinLevels;
}
export type BreakpointRequest =
  { action: 'add' | 'remove'; addr?: Address; symbol?: string } | { action: 'clear' | 'list' };
export interface Frame {
  generation?: number;
  part: string;
  width: number;
  height: number;
  rgb: Uint8Array;
}
export interface HostCapabilities {
  engine?: 'wasm' | 'native';
  disconnected?: boolean;
  esp32s3?: Esp32S3Settings;
  mode: 'browser-worker' | 'local-bridge' | 'vscode';
  workspace: boolean;
  customBuild: boolean;
  gdbServer: boolean;
  gdbAttached?: boolean;
  gdbEndpoint?: string;
}
export type Unsubscribe = () => void;
/** ADR-007: the component never needs to know whether its host is a Worker, socket or webview. */
export interface WorkbenchHost {
  subscribeSignals: import('./signals.js').SignalSource['subscribe'];
  readonly capabilities: HostCapabilities;
  readonly lastLoad?: LoadResponse;
  describe(): Promise<DescribeResponse>;
  registerPartPlugin(bytes: Uint8Array, sourceName?: string): Promise<PartRegistration>;
  unregisterPartPlugin(id: string): Promise<{ ok: true; id: string }>;
  registerChip(toml: string, sourceName?: string): Promise<RegisterChipResponse>;
  importBoard(toml: string, sourceName?: string): Promise<BoardPackResponse>;
  unregisterChip(id: string): Promise<{ ok: true; id: string }>;
  validateBoard(target: Target, board: CircuitDelta, useRef?: boolean): Promise<ValidateBoardResponse>;
  load(req: LoadRequest): Promise<LoadResponse>;
  run(): Promise<StateSnapshot>;
  resume(): Promise<StateSnapshot>;
  reload(): Promise<LoadResponse>;
  pause(): Promise<StateSnapshot>;
  step(count?: number): Promise<StateSnapshot>;
  reset(): Promise<StateSnapshot>;
  exportFlash(point: FlashPoint): Promise<FlashMedia>;
  applyFlash(point: FlashPoint, change: FlashChange): Promise<StateSnapshot>;
  setSpeed(target: SpeedTarget): Promise<{ target_speed: SpeedTarget }>;
  sendInput(input: Input): Promise<Receipt>;
  inspect<R extends InspectRequest>(req: R): Promise<Inspections[R['kind']]>;
  breakpoint(req: BreakpointRequest): Promise<{ breakpoints: number[] }>;
  exportTranscript(): Promise<TranscriptBundle>;
  loadTranscript(bundle: TranscriptBundle, force?: boolean): Promise<void>;
  getFrame(partId: string): Promise<Frame | null>;
  saveCircuit(board: CircuitDelta, layout: Layout, target?: Target): Promise<void>;
  onState(cb: (s: StateSnapshot) => void): Unsubscribe;
  onFrame(cb: (f: Frame) => void): Unsubscribe;
  onError(cb: (msg: string) => void): Unsubscribe;
  onCapabilities(cb: (c: HostCapabilities) => void): Unsubscribe;
}
