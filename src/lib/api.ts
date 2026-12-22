/** Real Tauri v2 IPC bridge implementing `window.api` (`DesktopAPI`). */
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import type { Confirmation } from '@/shared/confirmation'
import type { EngineProfile, EngineTest, RemoteModel } from '@/shared/engines'
import type {
  AppSettings,
  AudioFile,
  BackendEvent,
  DesktopAPI,
  ExportFormat,
  I18nPayload,
  Job,
  MicrophoneDevice,
  ModelAction,
  ModelQuantization,
  Options,
  Segment,
  Snapshot
} from '@/shared/types'
import type { UpdateCommand, UpdateState } from '@/shared/updates'

function hasTauriInternals(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

function subscribe<T>(eventName: string, callback: (payload: T) => void): () => void {
  if (!hasTauriInternals()) return () => {}
  let disposed = false
  let unlisten: UnlistenFn | undefined
  void listen<T>(eventName, (event) => {
    if (!disposed) callback(event.payload)
  })
    .then((fn) => {
      if (disposed) fn()
      else unlisten = fn
    })
    .catch(() => {})
  return () => {
    disposed = true
    if (unlisten) {
      unlisten()
      unlisten = undefined
    }
  }
}

function subscribeDragDrop(
  callback: (event: { type: 'enter' | 'over' | 'drop' | 'leave'; paths?: string[] }) => void
): () => void {
  if (!hasTauriInternals()) return () => {}
  let disposed = false
  let unlisten: UnlistenFn | undefined
  void getCurrentWebview()
    .onDragDropEvent((event) => {
      if (disposed) return
      const payload = event.payload
      if (payload.type === 'enter') callback({ type: 'enter', paths: payload.paths })
      else if (payload.type === 'over') callback({ type: 'over' })
      else if (payload.type === 'drop') callback({ type: 'drop', paths: payload.paths })
      else callback({ type: 'leave' })
    })
    .then((fn) => {
      if (disposed) fn()
      else unlisten = fn
    })
    .catch(() => {})
  return () => {
    disposed = true
    if (unlisten) {
      unlisten()
      unlisten = undefined
    }
  }
}

/** Normalizes both v1.5 flat events and raw `voztra-core` `BackendEvent` payloads. */
function normalizeCoreEvent(raw: BackendEvent & Record<string, unknown>): BackendEvent {
  if (raw.type === 'snapshot' && !raw.snapshot) {
    const { type: _type, ...rest } = raw
    return { type: 'state', snapshot: rest as unknown as Snapshot }
  }
  if (raw.type === 'job-complete') {
    return { ...raw, type: 'complete' }
  }
  if (raw.type === 'job-cancelled') {
    return { ...raw, type: 'cancelled' }
  }
  return raw
}

const api: DesktopAPI = {
  onConfirmation: (callback) => subscribe<Confirmation>('core:confirmation', callback),
  answerConfirmation: (id, accepted) => invoke<void>('answer_confirmation', { id, accepted }),
  applyEngine: (profile: EngineProfile, key?: string) =>
    invoke<EngineProfile | undefined>('apply_engine', { profile, key: key ?? null }),
  discardEngineDraft: (id) => invoke<void>('discard_engine_draft', { id }),
  saveEngine: (profile: EngineProfile, key?: string, remember?: boolean) =>
    invoke<EngineProfile>('save_engine', {
      profile,
      key: key ?? null,
      remember: remember ?? null
    }),
  deleteEngine: (id) => invoke<void>('delete_engine', { id }),
  switchEngine: (id) => invoke<void>('switch_engine', { id }),
  engineModels: (id) => invoke<RemoteModel[]>('engine_models', { id }),
  testEngine: (id) => invoke<EngineTest>('test_engine', { id }),
  listMicrophones: () => invoke<MicrophoneDevice[]>('list_microphones'),
  startMicrophone: (deviceId?: string | null) =>
    invoke<string>('start_microphone', { deviceId: deviceId || null }),
  finishMicrophone: (jobId) => invoke<void>('finish_microphone', { jobId }),
  updatesSnapshot: () => invoke<UpdateState>('updates_snapshot'),
  updateCommand: (command: UpdateCommand) => invoke<UpdateState>('update_command', { command }),
  setAutomaticUpdates: (value) => invoke<UpdateState>('set_automatic_updates', { value }),
  onUpdate: (callback) => subscribe<UpdateState>('core:update', callback),
  openReference: (url) => invoke<void>('open_reference', { url }),
  modelAction: (
    action: ModelAction,
    model?: string,
    options?: Options,
    quantization?: ModelQuantization
  ) =>
    invoke<void>('model_action', {
      action,
      model: model ?? null,
      quantization: quantization ?? options?.quantization ?? null,
      options: options ?? null
    }),
  snapshot: () => invoke<Snapshot>('snapshot'),
  selectFiles: () => invoke<AudioFile[]>('select_files'),
  importPaths: (paths) => invoke<AudioFile[]>('import_paths', { paths }),
  filePath: (file) => (file as File & { path?: string }).path || '',
  start: (fileId, options) => invoke<Job>('start_single', { fileId, options }),
  startRequest: (fileIds, options) => invoke<Snapshot>('start_request', { fileIds, options }),
  rename: (kind, id, title) => invoke<Snapshot>('rename_entry', { kind, id, title }),
  deleteJob: (id) => invoke<Snapshot>('delete_job', { id }),
  deleteRequest: (id) => invoke<Snapshot>('delete_request', { id }),
  searchHistory: (query) => invoke<Job[]>('search_history', { query }),
  cancel: () => invoke<void>('cancel'),
  exportJob: (jobId, format: ExportFormat, segments: Segment[]) =>
    invoke<boolean>('export_job', { jobId, format, segments }),
  getSettings: () => invoke<AppSettings>('get_settings'),
  updateSettings: (settings) =>
    invoke<AppSettings>('update_settings', {
      theme: settings.theme ?? null,
      locale: settings.locale ?? null
    }),
  i18nSnapshot: () => invoke<I18nPayload>('i18n_snapshot'),
  setLocale: (code) => invoke<I18nPayload>('set_locale', { code }),
  onEvent: (callback) =>
    subscribe<BackendEvent & Record<string, unknown>>('core:event', (payload) =>
      callback(normalizeCoreEvent(payload))
    ),
  onDragDrop: (callback) => subscribeDragDrop(callback)
}

if (typeof window !== 'undefined') {
  window.api = api
}

export { api }
