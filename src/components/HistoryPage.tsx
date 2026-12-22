import { useEffect, useState, type JSX } from 'react'
import { ArrowLeft, FileAudio, FolderOpen, LoaderCircle, Pencil, Search, Trash2 } from 'lucide-react'
import type { Job, Segment, TranscriptionRequest } from '@/shared/types'
import { useI18n } from '../lib/i18n'
import { statusLabels, requestStatus } from '../lib/history'
import { Button } from './ui/button'
import { Badge } from './ui/badge'
import { Input } from './ui/input'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter
} from './ui/dialog'
import { Choice } from './Choice'
import { TranscriptPanel } from './TranscriptPanel'

/** Local history powered by SQLite FTS5 instant search; renaming/deleting never touches audio files. */
export function HistoryPage({
  requests,
  jobs,
  selected,
  onSelect,
  onRename,
  onDeleteJob,
  onDeleteRequest,
  onEdit,
  onReplaceSegments,
  onUndo,
  onRedo,
  canUndo,
  canRedo,
  hasDraft,
  onExport
}: {
  requests: TranscriptionRequest[]
  jobs: Job[]
  selected?: string
  onSelect: (id: string) => void
  onRename: (kind: 'request' | 'job', id: string, name: string) => Promise<void>
  onDeleteJob: (id: string) => Promise<void>
  onDeleteRequest: (id: string) => Promise<void>
  onEdit: (i: number, text: string) => void
  onReplaceSegments?: (segments: Segment[]) => void
  onUndo?: () => boolean
  onRedo?: () => boolean
  canUndo?: boolean
  canRedo?: boolean
  hasDraft?: boolean
  onExport: (format: string) => Promise<void>
}): JSX.Element {
  const { t } = useI18n()
  const [query, setQuery] = useState('')
  const [searching, setSearching] = useState(false)
  const [ftsMatchIds, setFtsMatchIds] = useState<Set<string> | null>(null)
  const [now] = useState(() => Date.now())
  const [status, setStatus] = useState('all')
  const [period, setPeriod] = useState('all')
  const [opened, setOpened] = useState<string>()
  const [rename, setRename] = useState<{ kind: 'request' | 'job'; id: string; title: string }>()
  const [confirmDelete, setConfirmDelete] = useState<{
    kind: 'request' | 'job'
    id: string
    title: string
  }>()
  const [saving, setSaving] = useState(false)

  // Instant debounced SQLite FTS5 search against Rust backend.
  useEffect(() => {
    const trimmed = query.trim()
    if (!trimmed) {
      setFtsMatchIds(null)
      setSearching(false)
      return
    }
    let alive = true
    setSearching(true)
    const timer = window.setTimeout(() => {
      void window.api
        .searchHistory(trimmed)
        .then((matchedJobs) => {
          if (alive) setFtsMatchIds(new Set(matchedJobs.map((j) => j.id)))
        })
        .catch(() => {
          // Fall back gracefully to client-side filtering if backend is unavailable.
          if (alive) setFtsMatchIds(null)
        })
        .finally(() => {
          if (alive) setSearching(false)
        })
    }, 180)
    return () => {
      alive = false
      window.clearTimeout(timer)
    }
  }, [query])

  const request = requests.find((r) => r.id === opened)
  const children =
    request?.jobIds.map((id) => jobs.find((j) => j.id === id)).filter((j): j is Job => !!j) ?? []
  const selectedJob = children.find((j) => j.id === selected)

  const visible = requests.filter((r) => {
    const items = jobs.filter((j) => r.jobIds.includes(j.id))
    const trimmed = query.trim()
    const match = !trimmed
      ? true
      : ftsMatchIds !== null
        ? r.title.toLocaleLowerCase().includes(trimmed.toLocaleLowerCase()) ||
          items.some((j) => ftsMatchIds.has(j.id))
        : [
            r.title,
            ...items.map(
              (j) =>
                `${j.displayName ?? ''} ${j.file.name} ${j.segments.map((s) => s.text).join(' ')}`
            )
          ]
            .join(' ')
            .toLocaleLowerCase()
            .includes(trimmed.toLocaleLowerCase())
    const age = now - new Date(r.createdAt).getTime()
    return (
      match &&
      (status === 'all' || requestStatus(items) === status) &&
      (period === 'all' || age <= Number(period) * 86400000)
    )
  })

  return (
    <div className="space-y-5">
      {request ? (
        <>
          <div className="flex flex-wrap items-center gap-3">
            <Button
              variant="ghost"
              size="icon"
              aria-label="Voltar às solicitações"
              onClick={() => setOpened(undefined)}
            >
              <ArrowLeft />
            </Button>
            <div className="min-w-0 flex-1">
              <h2 className="text-lg font-semibold truncate" title={request.title}>
                {request.title}
              </h2>
              <p className="help">
                {new Date(request.createdAt).toLocaleString('pt-BR')} · {children.length} áudio(s)
              </p>
            </div>
            <Button
              variant="outline"
              size="sm"
              onClick={() => setRename({ kind: 'request', id: request.id, title: request.title })}
            >
              <Pencil />
              {t('common.rename')}
            </Button>
            <Button
              variant="ghost"
              size="sm"
              className="text-destructive hover:text-destructive"
              onClick={() =>
                setConfirmDelete({ kind: 'request', id: request.id, title: request.title })
              }
            >
              <Trash2 />
              {t('history.delete_request')}
            </Button>
          </div>
          <div className="panel divide-y">
            {children.map((job) => (
              <div
                key={job.id}
                className={`flex items-center gap-2 py-3 ${selected === job.id ? 'text-primary' : ''}`}
              >
                <Button
                  variant="ghost"
                  className="flex-1 min-w-0 justify-start"
                  onClick={() => onSelect(job.id)}
                >
                  <FileAudio />
                  <span className="truncate">{job.displayName || job.file.name}</span>
                </Button>
                <Badge variant="secondary">{statusLabels[job.status]}</Badge>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={`Renomear ${job.displayName || job.file.name}`}
                  onClick={() =>
                    setRename({ kind: 'job', id: job.id, title: job.displayName || job.file.name })
                  }
                >
                  <Pencil />
                </Button>
                <Button
                  variant="ghost"
                  size="icon"
                  className="text-muted-foreground hover:text-destructive"
                  aria-label={`${t('history.delete_job')} ${job.displayName || job.file.name}`}
                  disabled={job.status === 'running' || job.status === 'queued'}
                  onClick={() =>
                    setConfirmDelete({
                      kind: 'job',
                      id: job.id,
                      title: job.displayName || job.file.name
                    })
                  }
                >
                  <Trash2 />
                </Button>
              </div>
            ))}
          </div>
          {selectedJob && (
            <>
              <p className="help break-all">
                Arquivo original: {selectedJob.file.name} · {selectedJob.options.model} ·{' '}
                {selectedJob.options.device} · {selectedJob.options.computeType}
                {selectedJob.message ? ` · ${selectedJob.message}` : ''}
              </p>
              <TranscriptPanel
                job={selectedJob}
                onEdit={onEdit}
                onReplaceSegments={onReplaceSegments}
                onUndo={onUndo}
                onRedo={onRedo}
                canUndo={canUndo}
                canRedo={canRedo}
                hasDraft={hasDraft}
                onExport={onExport}
              />
            </>
          )}
        </>
      ) : (
        <>
          <div className="grid grid-cols-1 min-[820px]:grid-cols-[1fr_170px_170px] items-end gap-4">
            <div className="space-y-2">
              <label htmlFor="history-search" className="text-xs text-muted-foreground">
                {t('history.fts_hint')}
              </label>
              <div className="relative">
                {searching ? (
                  <LoaderCircle className="absolute left-3 top-2.5 size-4 text-primary animate-spin" />
                ) : (
                  <Search className="absolute left-3 top-2.5 size-4 text-muted-foreground" />
                )}
                <Input
                  id="history-search"
                  className="pl-9"
                  placeholder={t('history.search_placeholder')}
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                />
              </div>
            </div>
            <Choice
              label="Status"
              value={status}
              onChange={setStatus}
              items={[
                { value: 'all', label: 'Todos os status' },
                ...Object.entries(statusLabels).map(([value, label]) => ({ value, label }))
              ]}
            />
            <Choice
              label="Período"
              value={period}
              onChange={setPeriod}
              items={[
                { value: 'all', label: 'Todo o período' },
                { value: '1', label: 'Últimas 24 horas' },
                { value: '7', label: 'Últimos 7 dias' },
                { value: '30', label: 'Últimos 30 dias' }
              ]}
            />
          </div>
          <p className="help">
            {visible.length} solicitação(ões) · cada envio mantém seus áudios reunidos.
          </p>
          <div className="rounded-xl border bg-card divide-y">
            {visible.map((r) => {
              const items = jobs.filter((j) => r.jobIds.includes(j.id))
              const busy = items.some((j) => j.status === 'running' || j.status === 'queued')
              return (
                <div
                  key={r.id}
                  className="flex items-center gap-3 p-4 hover:bg-muted/40 transition-colors"
                >
                  <FolderOpen className="size-5 text-muted-foreground shrink-0" />
                  <button
                    className="min-w-0 flex-1 text-left cursor-pointer"
                    onClick={() => {
                      setOpened(r.id)
                      if (items[0]) onSelect(items[0].id)
                    }}
                  >
                    <span className="block truncate text-sm font-medium">{r.title}</span>
                    <span className="block text-xs text-muted-foreground mt-1">
                      {new Date(r.createdAt).toLocaleString('pt-BR')} · {items.length} áudios ·{' '}
                      {items.filter((j) => j.status === 'complete').length} concluídos ·{' '}
                      {items.filter((j) => ['error', 'interrupted'].includes(j.status)).length}{' '}
                      falhas/interrupções
                    </span>
                  </button>
                  <Badge variant="secondary">{statusLabels[requestStatus(items)]}</Badge>
                  <Button
                    variant="ghost"
                    size="icon"
                    aria-label={`Renomear solicitação ${r.title}`}
                    onClick={() => setRename({ kind: 'request', id: r.id, title: r.title })}
                  >
                    <Pencil />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon"
                    className="text-muted-foreground hover:text-destructive"
                    disabled={busy}
                    aria-label={`${t('history.delete_request')} ${r.title}`}
                    onClick={() => setConfirmDelete({ kind: 'request', id: r.id, title: r.title })}
                  >
                    <Trash2 />
                  </Button>
                </div>
              )
            })}
            {!visible.length && (
              <div className="empty">
                <FolderOpen className="size-8" />
                <h3>Nenhuma solicitação encontrada</h3>
                <p>
                  {requests.length
                    ? 'Ajuste a busca ou os filtros.'
                    : 'Suas transcrições serão salvas aqui automaticamente.'}
                </p>
              </div>
            )}
          </div>
        </>
      )}

      {/* Rename dialog */}
      <Dialog
        open={!!rename}
        onOpenChange={(open) => {
          if (!open && !saving) setRename(undefined)
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Renomear {rename?.kind === 'job' ? 'áudio' : 'solicitação'}</DialogTitle>
            <DialogDescription>
              Altera somente o nome exibido no histórico. O arquivo original é preservado.
            </DialogDescription>
          </DialogHeader>
          <form
            onSubmit={async (e) => {
              e.preventDefault()
              if (!rename) return
              setSaving(true)
              try {
                await onRename(rename.kind, rename.id, rename.title)
                setRename(undefined)
              } catch {
                /* Controller displays the error. */
              } finally {
                setSaving(false)
              }
            }}
          >
            <Input
              aria-label="Novo nome"
              autoFocus
              maxLength={160}
              value={rename?.title || ''}
              onChange={(e) => setRename((r) => (r ? { ...r, title: e.target.value } : r))}
            />
            <DialogFooter className="mt-5">
              <Button
                type="button"
                variant="outline"
                disabled={saving}
                onClick={() => setRename(undefined)}
              >
                {t('common.cancel')}
              </Button>
              <Button type="submit" disabled={saving || !rename?.title.trim()}>
                {t('common.save')}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      {/* Delete confirmation dialog */}
      <Dialog
        open={!!confirmDelete}
        onOpenChange={(open) => {
          if (!open && !saving) setConfirmDelete(undefined)
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t('history.delete_confirm_title')}</DialogTitle>
            <DialogDescription>
              {t('history.delete_confirm_desc')} ({confirmDelete?.title})
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              disabled={saving}
              onClick={() => setConfirmDelete(undefined)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              disabled={saving}
              onClick={async () => {
                if (!confirmDelete) return
                setSaving(true)
                try {
                  if (confirmDelete.kind === 'request') {
                    await onDeleteRequest(confirmDelete.id)
                    if (opened === confirmDelete.id) setOpened(undefined)
                  } else {
                    await onDeleteJob(confirmDelete.id)
                  }
                  setConfirmDelete(undefined)
                } catch {
                  /* Controller displays the error. */
                } finally {
                  setSaving(false)
                }
              }}
            >
              {t('common.delete')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
