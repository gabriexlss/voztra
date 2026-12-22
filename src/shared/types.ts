/** Shared frontend contracts matching `crates/voztra-protocol` serde JSON. */

export type ModelQuantization = 'q4_0' | 'q5_0' | 'q5_1' | 'q8_0' | 'f16'

export const MODEL_QUANTIZATIONS: readonly ModelQuantization[] = [
  'q4_0',
  'q5_0',
  'q5_1',
  'q8_0',
  'f16'
] as const

export interface QuantizationSpec {
  value: ModelQuantization
  shortLabel: string
  codeLabel: string
  rank: number
  /** Approximate disk/memory multiplier relative to F16 (1.0). */
  sizeMultiplier: number
  labelKey: string
  shortKey: string
  descriptionKey: string
}

export const QUANTIZATION_SPECS: readonly QuantizationSpec[] = [
  {
    value: 'q4_0',
    shortLabel: 'Q4',
    codeLabel: 'Q4_0',
    rank: 0,
    sizeMultiplier: 0.28,
    labelKey: 'model.quant.q4_0',
    shortKey: 'model.quant.q4_0.short',
    descriptionKey: 'model.quant.q4_0.desc'
  },
  {
    value: 'q5_0',
    shortLabel: 'Q5',
    codeLabel: 'Q5_0',
    rank: 1,
    sizeMultiplier: 0.34,
    labelKey: 'model.quant.q5_0',
    shortKey: 'model.quant.q5_0.short',
    descriptionKey: 'model.quant.q5_0.desc'
  },
  {
    value: 'q5_1',
    shortLabel: 'Q5.1',
    codeLabel: 'Q5_1',
    rank: 2,
    sizeMultiplier: 0.37,
    labelKey: 'model.quant.q5_1',
    shortKey: 'model.quant.q5_1.short',
    descriptionKey: 'model.quant.q5_1.desc'
  },
  {
    value: 'q8_0',
    shortLabel: 'INT8',
    codeLabel: 'Q8_0',
    rank: 3,
    sizeMultiplier: 0.54,
    labelKey: 'model.quant.q8_0',
    shortKey: 'model.quant.q8_0.short',
    descriptionKey: 'model.quant.q8_0.desc'
  },
  {
    value: 'f16',
    shortLabel: 'F16',
    codeLabel: 'F16',
    rank: 4,
    sizeMultiplier: 1.0,
    labelKey: 'model.quant.f16',
    shortKey: 'model.quant.f16.short',
    descriptionKey: 'model.quant.f16.desc'
  }
] as const

export function isQuantization(value: string | undefined): value is ModelQuantization {
  return (
    value === 'q4_0' ||
    value === 'q5_0' ||
    value === 'q5_1' ||
    value === 'q8_0' ||
    value === 'f16'
  )
}

export function quantSpec(value: ModelQuantization): QuantizationSpec {
  return QUANTIZATION_SPECS.find((spec) => spec.value === value) ?? QUANTIZATION_SPECS[3]
}

export function resolveQuantization(options: Pick<Options, 'quantization' | 'computeType'>): ModelQuantization {
  if (options.quantization && isQuantization(options.quantization)) return options.quantization
  if (isQuantization(options.computeType)) return options.computeType
  if (options.computeType === 'int8') return 'q8_0'
  if (options.computeType === 'float16') return 'f16'
  return 'q8_0'
}

export interface Options {
  model: string
  device: string
  computeType: string
  quantization?: ModelQuantization
  language: string
  threads: number
  vad: boolean
}

export interface WordTimestamp {
  word: string
  start: number
  end: number
  probability?: number
}

export interface Segment {
  timing?: 'approximate' | 'provider'
  start: number
  end: number
  text: string
  words?: WordTimestamp[]
}

export interface AudioFile {
  id: string
  name: string
  path: string
}

export type DeviceKind = 'cpu' | 'gpu' | 'other'

export interface Device {
  id: string
  name: string
  computeTypes: string[]
  kind?: DeviceKind
  backend?: string
  vramTotal?: number
  vramFree?: number
}

export interface GpuMetrics {
  index: number
  name?: string
  usage: number
  used: number
  total: number
  appUsed: number | null
  appUsage: number | null
}

export interface Metrics {
  cpu: number
  appCpu: number
  ram: number
  totalRam: number
  appRam: number
  coreRam: number
  memoryKind: string
  gpus: GpuMetrics[]
}

export interface ApiUsageRecord {
  inputTokens?: number
  outputTokens?: number
  totalTokens?: number
  audioSeconds?: number
  estimatedCostUsd?: number
  model?: string
  provider?: string
  raw?: unknown
}

export type JobStatus = 'queued' | 'running' | 'complete' | 'cancelled' | 'error' | 'interrupted'

export interface Job {
  engine?: import('./engines').EngineProfile
  usage?: ApiUsageRecord | unknown
  microphone?: boolean
  id: string
  requestId?: string
  displayName?: string
  file: AudioFile
  options: Options
  segments: Segment[]
  status: JobStatus
  createdAt: string
  message?: string
  postProcessMode?: string
  postProcessedText?: string
}

export interface QuantizationStatus {
  quantization: ModelQuantization
  installed: boolean
  partial: boolean
  bytes: number
  downloadBytes: number
  path?: string
}

export interface ModelEntry {
  name: string
  id?: string
  bytes: number
  installed: boolean
  partial: boolean
  downloadBytes: number
  estimated: boolean
  custom?: boolean
  quantizations?: QuantizationStatus[]
  variants?: QuantizationStatus[]
  error?: string
}

export interface Observation {
  model: string
  device: string
  computeType: string
  peakRam: number
  lastRam: number
  date: string
  benchmark?: BenchmarkResult
}

export interface BenchmarkResult {
  duration: number
  elapsed: number
  speed: number
  peakRam: number
  options: Options
}

export type ModelAction =
  | 'load'
  | 'unload'
  | 'download'
  | 'delete'
  | 'catalog'
  | 'metadata'
  | 'benchmark'

export interface BackendEvent {
  usage?: ApiUsageRecord | unknown
  type: string
  requestId?: string
  ok?: boolean
  result?: unknown
  snapshot?: Snapshot
  models?: ModelEntry[]
  model?: string
  quantization?: ModelQuantization
  cpuName?: string
  coreRam?: number
  jobId?: string
  message?: string
  level?: string
  devices?: Device[]
  threads?: number
  segment?: Segment
  segments?: Segment[]
  percent?: number | null
  processed?: number | null
  duration?: number | null
  elapsed?: number | null
  speed?: number | null
  eta?: number | null
  computeType?: string
  cpu?: number
  appCpu?: number
  ram?: number
  totalRam?: number
  appRam?: number
  memoryKind?: string
  gpus?: Metrics['gpus']
}

export interface TranscriptionRequest {
  id: string
  title: string
  createdAt: string
  jobIds: string[]
}

export interface Snapshot {
  engines?: import('./engines').EngineState
  requests: TranscriptionRequest[]
  activeJobId?: string
  modelState: 'unloaded' | 'loading' | 'loaded' | 'unloading'
  loaded?: Options
  operation?: string
  operationId?: string
  operationModel?: string
  models: ModelEntry[]
  observations: Observation[]
  cpuName: string
  totalRam: number
  ready: boolean
  devices: Device[]
  threads: number
  jobs: Job[]
  error?: string
}

export interface LocaleInfo {
  code: string
  name: string
  custom?: boolean
  external?: boolean
}

export interface I18nPayload {
  locale: string
  locales: LocaleInfo[]
  strings: Record<string, string>
  localesDir?: string
}

export type AppTheme = 'light' | 'dark' | 'system'

export interface AppSettings {
  version?: number
  theme: AppTheme
  locale: string
  autoUpdates?: boolean
  defaultOptions?: Options
}

export interface MicrophoneDevice {
  id: string
  name: string
  isDefault: boolean
  defaultSampleRate?: number
  defaultChannels?: number
}

export type ExportFormat = 'txt' | 'srt' | 'vtt' | 'json' | 'md' | 'docx' | 'csv'

export const EXPORT_FORMATS: readonly ExportFormat[] = [
  'txt',
  'srt',
  'vtt',
  'json',
  'md',
  'docx',
  'csv'
] as const

export interface DesktopAPI {
  onConfirmation(callback: (request: import('./confirmation').Confirmation) => void): () => void
  answerConfirmation(id: string, accepted: boolean): Promise<void>
  applyEngine(
    profile: import('./engines').EngineProfile,
    key?: string
  ): Promise<import('./engines').EngineProfile | undefined>
  discardEngineDraft(id: string): Promise<void>
  saveEngine(
    profile: import('./engines').EngineProfile,
    key?: string,
    remember?: boolean
  ): Promise<import('./engines').EngineProfile>
  deleteEngine(id: string): Promise<void>
  switchEngine(id: string): Promise<void>
  engineModels(id: string): Promise<import('./engines').RemoteModel[]>
  testEngine(id: string): Promise<import('./engines').EngineTest>
  listMicrophones(): Promise<MicrophoneDevice[]>
  startMicrophone(deviceId?: string | null): Promise<string>
  finishMicrophone(jobId: string): Promise<void>
  updatesSnapshot(): Promise<import('./updates').UpdateState>
  updateCommand(
    command: import('./updates').UpdateCommand
  ): Promise<import('./updates').UpdateState>
  setAutomaticUpdates(value: boolean): Promise<import('./updates').UpdateState>
  onUpdate(callback: (state: import('./updates').UpdateState) => void): () => void
  openReference(url: string): Promise<void>
  modelAction(
    action: ModelAction,
    model?: string,
    options?: Options,
    quantization?: ModelQuantization
  ): Promise<void>
  snapshot(): Promise<Snapshot>
  selectFiles(): Promise<AudioFile[]>
  importPaths(paths: string[]): Promise<AudioFile[]>
  filePath(file: File): string
  start(fileId: string, options: Options): Promise<Job>
  startRequest(fileIds: string[], options: Options): Promise<Snapshot>
  rename(kind: 'request' | 'job', id: string, title: string): Promise<Snapshot>
  deleteJob(id: string): Promise<Snapshot>
  deleteRequest(id: string): Promise<Snapshot>
  searchHistory(query: string): Promise<Job[]>
  cancel(): Promise<void>
  exportJob(jobId: string, format: ExportFormat, segments: Segment[]): Promise<boolean>
  getSettings(): Promise<AppSettings>
  updateSettings(settings: Partial<AppSettings>): Promise<AppSettings>
  i18nSnapshot(): Promise<I18nPayload>
  setLocale(code: string): Promise<I18nPayload>
  onEvent(callback: (event: BackendEvent) => void): () => void
  onDragDrop(
    callback: (event: {
      type: 'enter' | 'over' | 'drop' | 'leave'
      paths?: string[]
    }) => void
  ): () => void
}
