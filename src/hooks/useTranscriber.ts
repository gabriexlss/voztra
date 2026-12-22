import { useCallback, useEffect, useRef, useState } from 'react'
import { toast } from 'sonner'
import {
  resolveQuantization,
  type AudioFile,
  type BackendEvent,
  type Job,
  type Metrics,
  type ModelAction,
  type ModelQuantization,
  type Options,
  type Segment,
  type Snapshot
} from '@/shared/types'
import {
  canRedo as hasRedo,
  canUndo as hasUndo,
  createHistoryState,
  recordEdit,
  redoEdit,
  undoEdit,
  type TranscriptHistoryState
} from '@/lib/transcriptHistory'

interface Controller {
  system: Snapshot
  jobs: Job[]
  files: AudioFile[]
  selected?: string
  setSelected: (id: string) => void
  metrics?: Metrics
  progress?: BackendEvent
  error: string
  clearError: () => void
  stage: string
  partial: string
  running: boolean
  starting: boolean
  cancelling: boolean
  options: Options
  setOptions: (options: Options) => void
  addFiles: (paths?: string[]) => Promise<void>
  start: () => Promise<void>
  cancel: () => Promise<void>
  edit: (index: number, text: string) => void
  replaceSegments: (segments: Segment[]) => void
  undo: () => boolean
  redo: () => boolean
  canUndo: boolean
  canRedo: boolean
  hasDraft: boolean
  exportJob: (format: string) => Promise<void>
  modelAction: (
    action: ModelAction,
    model?: string,
    quantization?: ModelQuantization
  ) => Promise<void>
  rename: (kind: 'request' | 'job', id: string, title: string) => Promise<void>
  deleteJob: (id: string) => Promise<void>
  deleteRequest: (id: string) => Promise<void>
  remove: (id: string) => void
}

/** Rust backend owns the queue; React preserves selection, queued files, and unsaved drafts. */
export function useTranscriber(): Controller {
  const [system, setSystem] = useState<Snapshot>({
    requests: [],
    jobs: [],
    models: [],
    observations: [],
    modelState: 'unloaded',
    cpuName: 'Identificando…',
    totalRam: 0,
    ready: false,
    devices: [],
    threads: 1
  })
  const [jobs, setJobs] = useState<Job[]>([])
  const [files, setFiles] = useState<AudioFile[]>([])
  const [selected, setSelected] = useState<string>()
  const [metrics, setMetrics] = useState<Metrics>()
  const [progress, setProgress] = useState<BackendEvent>()
  const [error, setError] = useState('')
  const [stage, setStage] = useState('Iniciando motor nativo…')
  const [partial, setPartial] = useState('')
  const [cancelling, setCancelling] = useState(false)
  const [starting, setStarting] = useState(false)
  const startLock = useRef(false)
  const activeRef = useRef<string | undefined>(undefined)
  const drafts = useRef(new Map<string, Segment[]>())
  const histories = useRef(new Map<string, TranscriptHistoryState>())
  const jobsRef = useRef<Job[]>([])
  const selectedRef = useRef<string | undefined>(undefined)
  const [, setHistoryVersion] = useState(0)
  const bumpHistory = useCallback(() => setHistoryVersion((v) => v + 1), [])
  const [options, setOptions] = useState<Options>({
    model: 'small',
    device: 'cpu',
    computeType: 'q8_0',
    quantization: 'q8_0',
    language: 'auto',
    threads: 4,
    vad: true
  })

  useEffect(() => {
    jobsRef.current = jobs
  }, [jobs])

  useEffect(() => {
    selectedRef.current = selected
  }, [selected])

  const accept = useCallback((snapshot: Snapshot): void => {
    setSystem(snapshot)
    // Preserve unsaved transcript edits across incoming backend snapshots.
    const nextJobs = snapshot.jobs.map((job) => ({
      ...job,
      segments: drafts.current.get(job.id) ?? job.segments
    }))
    jobsRef.current = nextJobs
    setJobs(nextJobs)
    if (snapshot.activeJobId && snapshot.activeJobId !== activeRef.current) {
      const previousActive = activeRef.current
      activeRef.current = snapshot.activeJobId
      setProgress(undefined)
      // Do not steal focus if the user is reading an older transcript.
      setSelected((current) =>
        !current || current === previousActive ? snapshot.activeJobId : current
      )
      setStage('Preparando áudio…')
    } else if (!snapshot.activeJobId && activeRef.current) {
      activeRef.current = undefined
    }
    if (snapshot.loaded) {
      const loadedQuant = resolveQuantization(snapshot.loaded)
      setOptions((o) => ({
        ...o,
        model: snapshot.loaded!.model,
        device: snapshot.loaded!.device,
        computeType: snapshot.loaded!.computeType,
        quantization: loadedQuant,
        threads: snapshot.loaded!.threads
      }))
    } else if (snapshot.ready && snapshot.threads > 0) {
      setOptions((o) => ({ ...o, threads: Math.min(Math.max(1, o.threads), snapshot.threads) }))
    }
    if (snapshot.error) setError(snapshot.error)
  }, [])

  useEffect(() => {
    const unsubscribe = window.api.onEvent((event) => {
      if (event.type === 'state' && event.snapshot) accept(event.snapshot)
      if (event.type === 'metrics') {
        setMetrics(event as unknown as Metrics)
        setSystem((s) => {
          if (!s.loaded || !event.coreRam) return s
          const o = s.loaded
          const records = s.observations.map((r) => ({ ...r }))
          let record = records.find(
            (r) => r.model === o.model && r.device === o.device && r.computeType === o.computeType
          )
          if (!record) {
            record = {
              model: o.model,
              device: o.device,
              computeType: o.computeType,
              peakRam: 0,
              lastRam: 0,
              date: ''
            }
            records.push(record)
          }
          record.lastRam = event.coreRam
          record.peakRam = Math.max(record.peakRam, event.coreRam)
          record.date = new Date().toISOString()
          return { ...s, observations: records }
        })
      }
      if (event.type === 'download') setProgress(event)
      if (event.type === 'stage') setStage(event.message || 'Processando…')
      if (event.type === 'partial') setPartial(event.message || '')
      if (event.type === 'progress') setProgress(event)
      if (event.type === 'segment' && event.segment) {
        setJobs((list) => {
          const next = list.map((job) =>
            job.id === event.jobId ? { ...job, segments: [...job.segments, event.segment!] } : job
          )
          jobsRef.current = next
          return next
        })
      }
      if (['complete', 'cancelled', 'error', 'fatal'].includes(event.type)) {
        setPartial('')
        setCancelling(false)
        setStage(
          event.type === 'complete'
            ? 'Transcrição concluída'
            : event.type === 'cancelled'
              ? 'Cancelado · resultado parcial preservado'
              : 'Não foi possível concluir'
        )
        if (event.type === 'complete') {
          setProgress((p) => ({ ...p, type: 'progress', percent: 100 }))
          toast.success('Áudio transcrito')
        }
        if (event.type === 'error' || event.type === 'fatal') {
          setError(event.message || 'Erro no motor.')
        }
      }
      if (event.type === 'restarting') setStage(event.message || 'Reiniciando motor…')
    })

    window.api
      .snapshot()
      .then((s) => {
        accept(s)
        setSelected(s.activeJobId ?? s.jobs[0]?.id)
      })
      .catch((e) => setError(String(e)))

    return unsubscribe
  }, [accept])

  const addFiles = useCallback(async (paths?: string[]): Promise<void> => {
    try {
      const added = paths ? await window.api.importPaths(paths) : await window.api.selectFiles()
      if (added.length > 0) setFiles((list) => [...list, ...added])
    } catch (e) {
      setError(String(e))
    }
  }, [])

  async function start(): Promise<void> {
    if (startLock.current || !files.length) return
    startLock.current = true
    setStarting(true)
    setError('')
    const ids = files.map((file) => file.id)
    try {
      const snapshot = await window.api.startRequest(ids, options)
      accept(snapshot)
      setSelected(snapshot.activeJobId)
      setFiles((list) => list.filter((f) => !ids.includes(f.id)))
    } catch (e) {
      setError(String(e))
    } finally {
      startLock.current = false
      setStarting(false)
    }
  }

  async function cancel(): Promise<void> {
    setCancelling(true)
    try {
      await window.api.cancel()
    } catch (e) {
      setError(String(e))
      setCancelling(false)
    }
  }

  const applyJobSegments = useCallback((jobId: string, segments: Segment[]): void => {
    drafts.current.set(jobId, segments)
    const nextJobs = jobsRef.current.map((j) => (j.id === jobId ? { ...j, segments } : j))
    jobsRef.current = nextJobs
    setJobs(nextJobs)
  }, [])

  const edit = useCallback(
    (index: number, text: string): void => {
      const targetId = selectedRef.current
      const job = jobsRef.current.find((j) => j.id === targetId)
      if (!job || job.status === 'running' || job.status === 'queued') return
      const segments = job.segments.map((s, i) => (i === index ? { ...s, text } : s))
      const prevHistory = histories.current.get(job.id) ?? createHistoryState()
      const nextHistory = recordEdit(prevHistory, job.segments, segments, {
        kind: 'typing',
        segmentIndex: index
      })
      if (nextHistory !== prevHistory) {
        histories.current.set(job.id, nextHistory)
        bumpHistory()
      }
      applyJobSegments(job.id, segments)
    },
    [applyJobSegments, bumpHistory]
  )

  const replaceSegments = useCallback(
    (segments: Segment[]): void => {
      const targetId = selectedRef.current
      const job = jobsRef.current.find((j) => j.id === targetId)
      if (!job || job.status === 'running' || job.status === 'queued') return
      const prevHistory = histories.current.get(job.id) ?? createHistoryState()
      const nextHistory = recordEdit(prevHistory, job.segments, segments, { kind: 'atomic' })
      if (nextHistory === prevHistory) return
      histories.current.set(job.id, nextHistory)
      applyJobSegments(job.id, segments)
      bumpHistory()
    },
    [applyJobSegments, bumpHistory]
  )

  const undo = useCallback((): boolean => {
    const targetId = selectedRef.current
    const job = jobsRef.current.find((j) => j.id === targetId)
    if (!job || job.status === 'running' || job.status === 'queued') return false
    const history = histories.current.get(job.id)
    if (!history) return false
    const result = undoEdit(history, job.segments)
    if (!result) return false
    histories.current.set(job.id, result.state)
    applyJobSegments(job.id, result.segments)
    bumpHistory()
    return true
  }, [applyJobSegments, bumpHistory])

  const redo = useCallback((): boolean => {
    const targetId = selectedRef.current
    const job = jobsRef.current.find((j) => j.id === targetId)
    if (!job || job.status === 'running' || job.status === 'queued') return false
    const history = histories.current.get(job.id)
    if (!history) return false
    const result = redoEdit(history, job.segments)
    if (!result) return false
    histories.current.set(job.id, result.state)
    applyJobSegments(job.id, result.segments)
    bumpHistory()
    return true
  }, [applyJobSegments, bumpHistory])

  async function exportJob(format: string): Promise<void> {
    const job = jobsRef.current.find((j) => j.id === selectedRef.current)
    if (!job) return
    try {
      // Clear draft and edit history ONLY when export_job explicitly returns true.
      if (await window.api.exportJob(job.id, format, job.segments)) {
        drafts.current.delete(job.id)
        histories.current.delete(job.id)
        bumpHistory()
        toast.success('Transcrição exportada')
      }
    } catch (e) {
      setError(String(e))
    }
  }

  async function modelAction(
    action: ModelAction,
    model?: string,
    quantization?: ModelQuantization
  ): Promise<void> {
    setError('')
    if (action === 'download') setProgress(undefined)
    const targetQuant = quantization ?? resolveQuantization(options)
    try {
      await window.api.modelAction(
        action,
        model ?? options.model,
        { ...options, quantization: targetQuant, computeType: targetQuant },
        targetQuant
      )
    } catch (e) {
      setError(String(e))
    } finally {
      setCancelling(false)
    }
  }

  async function rename(kind: 'request' | 'job', id: string, title: string): Promise<void> {
    try {
      accept(await window.api.rename(kind, id, title))
      toast.success('Nome atualizado')
    } catch (e) {
      setError(String(e))
      throw e
    }
  }

  async function deleteJob(id: string): Promise<void> {
    try {
      const snap = await window.api.deleteJob(id)
      drafts.current.delete(id)
      histories.current.delete(id)
      bumpHistory()
      accept(snap)
      if (selected === id) setSelected(snap.activeJobId ?? snap.jobs[0]?.id)
      toast.success('Removido do histórico')
    } catch (e) {
      setError(String(e))
      throw e
    }
  }

  async function deleteRequest(id: string): Promise<void> {
    try {
      const snap = await window.api.deleteRequest(id)
      accept(snap)
      toast.success('Removido do histórico')
    } catch (e) {
      setError(String(e))
      throw e
    }
  }

  const selectedHistory = selected ? histories.current.get(selected) : undefined

  return {
    system,
    jobs,
    files,
    selected,
    setSelected,
    metrics,
    progress,
    error,
    clearError: () => setError(''),
    stage,
    partial,
    running: !!system.activeJobId || system.jobs.some((j) => j.status === 'queued'),
    starting,
    cancelling,
    options,
    setOptions,
    addFiles,
    start,
    cancel,
    edit,
    replaceSegments,
    undo,
    redo,
    canUndo: hasUndo(selectedHistory),
    canRedo: hasRedo(selectedHistory),
    hasDraft: !!selected && drafts.current.has(selected),
    exportJob,
    modelAction,
    rename,
    deleteJob,
    deleteRequest,
    remove: (id: string) => setFiles((list) => list.filter((f) => f.id !== id))
  }
}
