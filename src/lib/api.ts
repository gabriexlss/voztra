/**
 * Wave T0 bootstrap stub implementing `window.api` (`DesktopAPI`).
 * Wave T1 (`tauri-frontend`) replaces this with Tauri v2 `invoke()` / `listen()` calls.
 */
import type { DesktopAPI, Snapshot } from '@/shared/types'
import type { UpdateState } from '@/shared/updates'

const EMPTY_SNAPSHOT: Snapshot = {
  requests: [],
  modelState: 'unloaded',
  models: [],
  observations: [],
  cpuName: '',
  totalRam: 0,
  ready: false,
  devices: [],
  threads: 1,
  jobs: []
}

const EMPTY_UPDATE_STATE: UpdateState = {
  version: '2.0.0',
  mode: 'development',
  dataPath: '',
  automatic: false,
  status: 'idle'
}

const noopUnsubscribe = (): (() => void) => () => {}

const api: DesktopAPI = {
  onConfirmation: () => noopUnsubscribe(),
  answerConfirmation: async () => {},
  applyEngine: async (profile) => profile,
  discardEngineDraft: async () => {},
  cudaAction: async () => ({
    installed: false,
    bytes: 0,
    downloadBytes: 0,
    supported: false
  }),
  saveEngine: async (profile) => profile,
  deleteEngine: async () => {},
  switchEngine: async () => {},
  engineModels: async () => [],
  testEngine: async () => ({ text: '', elapsed: 0, model: '' }),
  startMicrophone: async () => {
    throw new Error('Microphone backend is not connected in Wave T0 bootstrap.')
  },
  microphoneFrame: async () => {},
  finishMicrophone: async () => {},
  updatesSnapshot: async () => EMPTY_UPDATE_STATE,
  updateCommand: async () => EMPTY_UPDATE_STATE,
  setAutomaticUpdates: async (automatic) => ({ ...EMPTY_UPDATE_STATE, automatic }),
  onUpdate: () => noopUnsubscribe(),
  openReference: async () => {},
  modelAction: async () => {},
  snapshot: async () => EMPTY_SNAPSHOT,
  selectFiles: async () => [],
  importPaths: async () => [],
  filePath: (file) => file.name,
  start: async () => {
    throw new Error('Transcription backend is not connected in Wave T0 bootstrap.')
  },
  startRequest: async () => EMPTY_SNAPSHOT,
  rename: async () => EMPTY_SNAPSHOT,
  cancel: async () => {},
  exportJob: async () => false,
  onEvent: () => noopUnsubscribe()
}

if (typeof window !== 'undefined' && !window.api) {
  window.api = api
}

export { api }
