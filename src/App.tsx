import { useEffect, useState, lazy, Suspense, type JSX } from 'react'
import {
  AudioLines,
  Library,
  History,
  Settings,
  LoaderCircle,
  ShieldCheck,
  Activity,
  ChevronDown,
  X,
  Monitor,
  Sun,
  Moon,
  NotebookText,
  Cpu
} from 'lucide-react'
import { Toaster, toast } from 'sonner'
import { useTranscriber } from './hooks/useTranscriber'
import { useMicrophone } from './hooks/useMicrophone'
import { useI18n } from './lib/i18n'
import { applyTheme, readTheme, type Theme } from './lib/theme'
import { statusLabels } from './lib/history'
import { FileQueue } from './components/FileQueue'
import { SettingsPanel } from './components/SettingsPanel'
import { TranscriptPanel } from './components/TranscriptPanel'
import { TranscriptionProgress } from './components/TranscriptionProgress'
import { ResourceMonitor } from './components/ResourceMonitor'
import { HistoryPage } from './components/HistoryPage'
import { UpdatesPanel } from './components/UpdatesPanel'
import { ReleaseNotes } from './components/ReleaseNotes'
import { ConfirmationHost } from './components/ConfirmationHost'
import { EngineSwitcher } from './components/engines/EngineSwitcher'
import { Button } from './components/ui/button'
import { Progress } from './components/ui/progress'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from './components/ui/tooltip'
import { isLive } from '@/shared/engines'
import brandIcon from './assets/brand/icon.png'

const ModelControl = lazy(() =>
  import('./components/ModelControl').then((m) => ({ default: m.ModelControl }))
)
const ModelLibrary = lazy(() =>
  import('./components/ModelLibrary').then((m) => ({ default: m.ModelLibrary }))
)
const CudaPanel = lazy(() =>
  import('./components/engines/CudaPanel').then((m) => ({ default: m.CudaPanel }))
)
const RemoteModels = lazy(() =>
  import('./components/engines/RemoteModels').then((m) => ({ default: m.RemoteModels }))
)
const EnginesPage = lazy(() =>
  import('./components/engines/EnginesPage').then((m) => ({ default: m.EnginesPage }))
)
const MicrophonePanel = lazy(() =>
  import('./components/engines/MicrophonePanel').then((m) => ({ default: m.MicrophonePanel }))
)

const operationLabels: Record<string, string> = {
  'switch-engine': 'Encerrando motor anterior',
  'api-test': 'Testando com áudio sintético',
  'api-models': 'Consultando modelos do provedor',
  load: 'Carregando modelo na memória',
  unload: 'Liberando memória',
  download: 'Baixando modelo',
  delete: 'Excluindo modelo',
  metadata: 'Consultando tamanho online',
  catalog: 'Lendo armazenamento',
  benchmark: 'Testando desempenho'
}

/** Persistent shell: switching pages never unmounts controllers or stops active engines. */
export default function App(): JSX.Element {
  const { t } = useI18n()
  const c = useTranscriber()
  const capture = useMicrophone()
  const remote = !!c.system.engines && c.system.engines.activeId !== 'whisper'
  const connection = c.system.engines?.profiles.find((p) => p.id === c.system.engines?.activeId)
  const [page, setPage] = useState('transcription')
  const [resources, setResources] = useState(false)
  const [theme, setTheme] = useState<Theme>(readTheme)

  const pages = [
    {
      id: 'transcription',
      label: t('nav.transcription'),
      title: t('shell.page_title.transcription'),
      icon: AudioLines,
      description: t('shell.page_desc.transcription')
    },
    {
      id: 'engines',
      label: t('nav.engines'),
      title: t('nav.engines'),
      icon: Cpu,
      description: t('shell.page_desc.engines')
    },
    {
      id: 'models',
      label: t('nav.models'),
      title: t('nav.models'),
      icon: Library,
      description: t('shell.page_desc.models')
    },
    {
      id: 'gpu',
      label: t('nav.gpu'),
      title: t('nav.gpu'),
      icon: Monitor,
      description: t('shell.page_desc.gpu')
    },
    {
      id: 'history',
      label: t('nav.history'),
      title: t('nav.history'),
      icon: History,
      description: t('shell.page_desc.history')
    },
    {
      id: 'settings',
      label: t('nav.settings'),
      title: t('nav.settings'),
      icon: Settings,
      description: t('shell.page_desc.settings')
    },
    {
      id: 'news',
      label: t('nav.updates'),
      title: t('nav.updates'),
      icon: NotebookText,
      description: t('shell.page_desc.news')
    }
  ]

  useEffect(() => {
    return window.api.onUpdate((update) => {
      if (update.status === 'available' || update.status === 'downloaded') {
        toast(
          update.status === 'available'
            ? t('updates.available', { version: update.availableVersion ?? '' })
            : 'Atualização pronta para instalar',
          {
            id: 'app-update',
            action: { label: 'Ver', onClick: () => setPage('settings') }
          }
        )
      }
    })
  }, [t])

  // Sync saved backend theme on startup without overriding instant local theme boot.
  useEffect(() => {
    void window.api
      .getSettings()
      .then((settings) => {
        if (settings?.theme && ['light', 'dark', 'system'].includes(settings.theme)) {
          setTheme(settings.theme)
          localStorage.setItem('appearance', settings.theme)
          applyTheme(settings.theme)
        }
      })
      .catch(() => {})
  }, [])

  const current = pages.find((p) => p.id === page) ?? pages[0]
  const job = c.jobs.find((j) => j.id === c.selected)
  const activeJob = c.jobs.find((j) => j.id === c.system.activeJobId)
  const latestRequest = c.system.requests[0]
  const requestJobs = latestRequest ? c.jobs.filter((j) => latestRequest.jobIds.includes(j.id)) : []

  function changeTheme(next: Theme): void {
    setTheme(next)
    localStorage.setItem('appearance', next)
    applyTheme(next)
    void window.api.updateSettings({ theme: next }).catch(() => {})
  }

  return (
    <TooltipProvider>
      <ConfirmationHost />
      <Suspense fallback={<p className="p-6">{t('common.loading')}</p>}>
        <div className="app-shell">
          <aside className="sidebar">
            <div className="flex items-center gap-3 px-3 py-6">
              <img src={brandIcon} alt="" className="size-10" />
              <div className="min-w-0">
                <p className="font-semibold tracking-tight text-lg">{t('app.name')}</p>
                <p className="text-[11px] text-muted-foreground truncate">{t('shell.subtitle')}</p>
              </div>
            </div>
            <nav aria-label="Navegação principal" className="space-y-1 mt-3">
              {pages.map((p) => (
                <Button
                  key={p.id}
                  variant="ghost"
                  className={`nav-item justify-start ${page === p.id ? 'nav-active' : ''}`}
                  aria-current={page === p.id ? 'page' : undefined}
                  onClick={() => setPage(p.id)}
                >
                  <p.icon />
                  {p.label}
                </Button>
              ))}
            </nav>
            <div className="mt-auto p-3 text-xs text-muted-foreground space-y-3">
              <div className="flex items-center gap-2">
                {c.system.ready ? (
                  <ShieldCheck className="size-4 text-primary" />
                ) : (
                  <LoaderCircle className="size-4 animate-spin" />
                )}
                <span>{c.system.ready ? t('shell.connected') : t('shell.connecting')}</span>
              </div>
              <p className="leading-relaxed">
                {remote ? t('shell.privacy_api') : t('shell.privacy_local')}
              </p>
              <p className="text-[10px]">
                {remote ? connection?.name : 'Whisper · Vulkan / CPU'} · 2.0.0
              </p>
            </div>
          </aside>

          <div className="min-w-0 flex flex-col">
            <header className="app-header">
              <div>
                <span className="text-sm font-medium">{current.label}</span>
              </div>
              <div className="flex items-center gap-3 ml-auto">
                <EngineSwitcher
                  state={c.system.engines}
                  busy={
                    c.running ||
                    (!!c.system.operation && c.system.operation !== 'api-models') ||
                    !c.system.ready ||
                    capture.starting
                  }
                  onManage={() => setPage('engines')}
                />
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button
                      variant="ghost"
                      size="sm"
                      aria-expanded={resources}
                      onClick={() => setResources(!resources)}
                    >
                      <Activity className="size-4" />
                      <span className="tabular-nums text-xs">
                        {t('monitor.cpu')} {c.metrics ? `${c.metrics.cpu.toFixed(0)}%` : '—'}
                        <span className="mx-3 text-border">|</span>
                        {t('monitor.ram')}{' '}
                        {c.metrics ? `${(c.metrics.ram / 1024 ** 3).toFixed(1)} GiB` : '—'}
                      </span>
                      <ChevronDown className={resources ? 'rotate-180' : ''} />
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent>{t('monitor.title')}</TooltipContent>
                </Tooltip>
              </div>
            </header>

            {resources && (
              <div className="px-7 py-5 border-b bg-card">
                <ResourceMonitor metrics={c.metrics} device={c.options.device} />
              </div>
            )}

            <main className="page-content">
              <div className="mb-7">
                <h1 className="text-2xl font-semibold tracking-tight">{current.title}</h1>
                <p className="text-sm text-muted-foreground mt-2">{current.description}</p>
              </div>

              {c.error && (
                <div
                  role="alert"
                  className="mb-5 rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-sm flex items-start gap-4"
                >
                  <span className="flex-1 break-words">{c.error}</span>
                  <Button
                    variant="ghost"
                    size="icon"
                    aria-label={t('shell.dismiss')}
                    onClick={c.clearError}
                  >
                    <X />
                  </Button>
                </div>
              )}

              {!remote && page === 'transcription' && (
                <div className="mb-6">
                  <ModelControl
                    system={c.system}
                    options={c.options}
                    metrics={c.metrics}
                    running={c.running}
                    onChange={c.setOptions}
                    onAction={c.modelAction}
                    onSettings={() => setPage('models')}
                    onConfigure={() => setPage('transcription')}
                  />
                </div>
              )}

              {remote && page === 'transcription' && (
                <div className="panel mb-6 flex items-center justify-between gap-4">
                  <div>
                    <p className="text-sm font-medium">
                      {connection?.name} · {connection?.model || 'Escolha um modelo'}
                    </p>
                    <p className="help break-all mt-1">Destino: {connection?.baseUrl}</p>
                  </div>
                  <Button variant="outline" onClick={() => setPage('engines')}>
                    Configurar motor
                  </Button>
                </div>
              )}

              {c.system.operation && (
                <div className="panel mb-6 space-y-3" role="status">
                  <div className="flex items-center gap-3">
                    <LoaderCircle className="size-4 animate-spin text-primary" />
                    <strong className="text-sm flex-1">
                      {operationLabels[c.system.operation] ?? c.system.operation}
                      {c.system.operationModel ? ` · ${c.system.operationModel}` : ''}
                    </strong>
                    {['load', 'download', 'benchmark', 'api-test', 'api-models'].includes(
                      c.system.operation
                    ) && (
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={c.cancelling}
                        onClick={() => void c.cancel()}
                      >
                        {t('common.cancel')}
                      </Button>
                    )}
                  </div>
                  {c.system.operation === 'download' && (
                    <>
                      <Progress
                        aria-label="Download do modelo"
                        value={c.progress?.type === 'download' ? c.progress.percent : null}
                      />
                      <p className="help">
                        {c.progress?.type === 'download'
                          ? c.progress.message
                          : t('transcription.stage_download')}
                      </p>
                    </>
                  )}
                </div>
              )}

              <div key={page} className="animate-in fade-in-0 duration-150">
                {page === 'engines' && (
                  <EnginesPage
                    state={c.system.engines}
                    onModels={() => setPage('models')}
                    busy={c.running || !!c.system.operation || !c.system.ready || capture.starting}
                  />
                )}

                {page === 'transcription' && isLive(connection?.protocol) && (
                  <MicrophonePanel
                    capture={capture}
                    busy={c.running || !!c.system.operation || !c.system.ready}
                  />
                )}

                {page === 'news' && <ReleaseNotes />}

                {page === 'transcription' && (
                  <div className="grid grid-cols-1 min-[1150px]:grid-cols-[0.8fr_1.2fr] items-start gap-6">
                    <section className="panel">
                      <div className="flex justify-between mb-4">
                        <h2 className="font-semibold text-sm">{t('transcription.queue_title')}</h2>
                        <span className="help">{c.files.length} selecionado(s)</span>
                      </div>
                      <FileQueue files={c.files} onAdd={c.addFiles} onRemove={c.remove} />
                      {c.running && !!c.files.length && (
                        <p className="help mt-4">
                          Estes novos arquivos ficam para o próximo envio.
                        </p>
                      )}
                    </section>

                    <div className="min-w-0 space-y-6">
                      <TranscriptionProgress
                        running={c.running}
                        cancelling={c.cancelling}
                        stage={
                          c.running
                            ? c.stage
                            : (remote ? !!connection?.model : c.system.modelState === 'loaded')
                              ? c.progress?.percent === 100
                                ? 'Transcrição concluída'
                                : 'Pronto para transcrever'
                              : remote
                                ? 'Escolha um modelo na aba Modelos'
                                : 'Carregue um modelo para transcrever'
                        }
                        progress={c.progress}
                        job={activeJob || job}
                        queued={c.files.length}
                        canStart={
                          !!c.files.length &&
                          c.system.ready &&
                          (remote ? !!connection?.model : c.system.modelState === 'loaded') &&
                          !capture.starting &&
                          !c.system.operation &&
                          !c.starting
                        }
                        onStart={() => void c.start()}
                        onCancel={c.cancel}
                      />

                      {!!requestJobs.length && (
                        <div className="panel">
                          <div className="flex items-center justify-between gap-4 mb-3">
                            <h2 className="text-sm font-semibold truncate">
                              {latestRequest?.title}
                            </h2>
                            <Button variant="ghost" size="sm" onClick={() => setPage('history')}>
                              {t('nav.history')}
                            </Button>
                          </div>
                          <div className="flex flex-wrap gap-2">
                            {requestJobs.map((j) => (
                              <Button
                                key={j.id}
                                variant={j.id === c.selected ? 'secondary' : 'ghost'}
                                size="sm"
                                className="max-w-full"
                                onClick={() => c.setSelected(j.id)}
                              >
                                <span className="truncate">{j.displayName || j.file.name}</span>
                                <span className="text-xs text-muted-foreground">
                                  {statusLabels[j.status]}
                                </span>
                              </Button>
                            ))}
                          </div>
                        </div>
                      )}

                      {!!c.partial && (
                        <div role="status" className="panel text-sm text-muted-foreground">
                          <p className="help mb-2">Prévia Live · pode mudar até a confirmação</p>
                          {c.partial}
                        </div>
                      )}

                      <TranscriptPanel
                        job={job}
                        onEdit={c.edit}
                        onReplaceSegments={c.replaceSegments}
                        onUndo={c.undo}
                        onRedo={c.redo}
                        canUndo={c.canUndo}
                        canRedo={c.canRedo}
                        hasDraft={c.hasDraft}
                        onExport={c.exportJob}
                      />
                    </div>
                  </div>
                )}

                {page === 'gpu' && (
                  <CudaPanel
                    system={c.system}
                    busy={c.running || !!c.system.operation || !c.system.ready}
                    onAction={c.modelAction}
                  />
                )}

                {page === 'models' && remote && connection && (
                  <RemoteModels
                    key={connection.id}
                    profile={connection}
                    busy={c.running || !!c.system.operation || !c.system.ready}
                    onConfigure={() => setPage('engines')}
                  />
                )}

                {page === 'models' && !remote && (
                  <ModelLibrary
                    system={c.system}
                    running={c.running || remote}
                    progress={c.progress}
                    onAction={c.modelAction}
                    onCancel={c.cancel}
                  />
                )}

                {page === 'history' && (
                  <HistoryPage
                    requests={c.system.requests}
                    jobs={c.jobs}
                    selected={c.selected}
                    onSelect={c.setSelected}
                    onRename={c.rename}
                    onDeleteJob={c.deleteJob}
                    onDeleteRequest={c.deleteRequest}
                    onEdit={c.edit}
                    onReplaceSegments={c.replaceSegments}
                    onUndo={c.undo}
                    onRedo={c.redo}
                    canUndo={c.canUndo}
                    canRedo={c.canRedo}
                    hasDraft={c.hasDraft}
                    onExport={c.exportJob}
                  />
                )}

                {page === 'settings' && (
                  <div className="space-y-6">
                    <SettingsPanel
                      onLocaleChanged={(code) => {
                        void window.api.updateSettings({ locale: code }).catch(() => {})
                      }}
                    />

                    <section className="panel">
                      <h2 className="font-semibold">{t('settings.appearance_title')}</h2>
                      <p className="help mt-2 mb-5">{t('settings.appearance_desc')}</p>
                      <div className="grid grid-cols-3 gap-4">
                        {(
                          [
                            { id: 'light', label: t('settings.theme_light'), icon: Sun },
                            { id: 'dark', label: t('settings.theme_dark'), icon: Moon },
                            { id: 'system', label: t('settings.theme_system'), icon: Monitor }
                          ] as const
                        ).map((item) => (
                          <Button
                            key={item.id}
                            variant={theme === item.id ? 'default' : 'outline'}
                            className="h-24 flex-col gap-3"
                            aria-pressed={theme === item.id}
                            onClick={() => changeTheme(item.id)}
                          >
                            <item.icon className="size-5" />
                            {item.label}
                          </Button>
                        ))}
                      </div>
                      <div className="border-t mt-6 pt-5 space-y-2">
                        <h3 className="text-sm font-medium">{t('settings.motion_title')}</h3>
                        <p className="help">{t('settings.motion_desc')}</p>
                        <h3 className="text-sm font-medium pt-3">
                          {t('settings.local_processing_title')}
                        </h3>
                        <p className="help">{t('settings.local_processing_desc')}</p>
                      </div>
                    </section>

                    <UpdatesPanel busy={c.running || !!c.system.operation} />
                  </div>
                )}
              </div>
            </main>
          </div>
        </div>
        <Toaster
          theme={theme}
          closeButton
          position="bottom-right"
          containerAriaLabel="Notificações"
          toastOptions={{ closeButtonAriaLabel: t('common.close') }}
        />
      </Suspense>
    </TooltipProvider>
  )
}
