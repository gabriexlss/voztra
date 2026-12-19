import { useState, type JSX } from 'react'
import {
  Check,
  Download,
  ExternalLink,
  FolderPlus,
  GitCompareArrows,
  HardDrive,
  RefreshCw,
  Trash2,
  X
} from 'lucide-react'
import { toast } from 'sonner'
import {
  QUANTIZATION_SPECS,
  type BackendEvent,
  type ModelAction,
  type ModelEntry,
  type ModelQuantization,
  type QuantizationStatus,
  type Snapshot
} from '@/shared/types'
import { useI18n } from '../lib/i18n'
import {
  cpus,
  cpuSource,
  detectCpu,
  estimateForQuantization,
  referenceDate,
  compareCpu
} from '../lib/requirements'
import { modelInfo, size } from '../lib/catalog'
import { Button } from './ui/button'
import { Badge } from './ui/badge'
import { Progress } from './ui/progress'
import { Tabs, TabsContent, TabsList, TabsTrigger } from './ui/tabs'

function Rating({ label, value }: { label: string; value: number }): JSX.Element {
  return (
    <div className="flex items-center justify-between gap-4 text-xs">
      <span className="text-muted-foreground">{label}</span>
      <span className="flex items-center gap-1" role="img" aria-label={`${label}: ${value} de 5`}>
        {Array.from({ length: 5 }, (_, i) => (
          <span
            key={i}
            className={`h-1.5 w-5 rounded-sm ${i < value ? 'bg-primary' : 'bg-muted'}`}
          />
        ))}
        <span className="ml-2 tabular-nums">{value}/5</span>
      </span>
    </div>
  )
}

function getQuantStatus(
  entry: ModelEntry | undefined,
  q: ModelQuantization
): QuantizationStatus | undefined {
  const list = entry?.quantizations ?? entry?.variants ?? []
  return list.find((item) => item.quantization === q)
}

function totalInstalledBytes(entry: ModelEntry | undefined): number {
  if (!entry) return 0
  const list = entry.quantizations ?? entry.variants ?? []
  if (list.length > 0) return list.reduce((acc, q) => acc + (q.bytes || 0), 0)
  return entry.bytes || 0
}

/**
 * Pure download & local library manager (no load/unload clutter).
 * Manages all 8 built-in Whisper models across all 5 GGML quantization tiers.
 */
export function ModelLibrary({
  system,
  running,
  progress,
  onAction,
  onCancel
}: {
  system: Snapshot
  running: boolean
  progress?: BackendEvent
  onAction: (action: ModelAction, name?: string, quantization?: ModelQuantization) => Promise<void>
  onCancel: () => Promise<void>
}): JSX.Element {
  const { t } = useI18n()
  const [comparison, setComparison] = useState<string[]>(['small', 'large-v3', 'turbo'])
  const [tab, setTab] = useState('library')
  const busy = !!system.operation || running || !system.ready
  const actual = detectCpu(system.cpuName)
  const diskTotal = system.models.reduce((sum, m) => sum + totalInstalledBytes(m), 0)
  const installedFiles = system.models.reduce((sum, m) => {
    const list = m.quantizations ?? m.variants ?? []
    if (list.length > 0) return sum + list.filter((q) => q.installed).length
    return sum + (m.installed ? 1 : 0)
  }, 0)

  const toggle = (name: string): void =>
    setComparison((list) =>
      list.includes(name)
        ? list.filter((n) => n !== name)
        : list.length < 3
          ? [...list, name]
          : list
    )

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="space-y-1">
          <p className="text-sm font-medium flex items-center gap-2">
            <HardDrive className="size-4 text-primary" />
            {t('models.installed_count', { count: installedFiles })} ·{' '}
            {t('models.disk_usage', { size: size(diskTotal) })}
          </p>
          <p className="help">{t('models.library_hint')}</p>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button
            variant="outline"
            size="sm"
            onClick={() => toast.info(t('models.import_local_soon'))}
          >
            <FolderPlus />
            {t('models.import_local')}
          </Button>
          <Button variant="outline" size="sm" disabled={busy} onClick={() => void onAction('catalog')}>
            <RefreshCw />
            {t('models.refresh_catalog')}
          </Button>
        </div>
      </div>

      <Tabs value={tab} onValueChange={setTab}>
        <TabsList>
          <TabsTrigger value="library">Biblioteca</TabsTrigger>
          <TabsTrigger value="compare">
            <GitCompareArrows className="size-4" />
            Comparar modelos
          </TabsTrigger>
        </TabsList>

        <TabsContent value="library" className="mt-5">
          <div className="grid grid-cols-1 min-[1180px]:grid-cols-2 gap-5">
            {Object.entries(modelInfo).map(([name, info]) => {
              const entry = system.models.find((m) => m.name === name || m.id === name)
              const q5Est = estimateForQuantization(name, false, 'q5_1')
              const cpuStatus = compareCpu(system.cpuName, q5Est.minimum, q5Est.recommended)
              const usedBytes = totalInstalledBytes(entry)
              const isModelInstalled =
                (entry?.quantizations ?? entry?.variants ?? []).some((q) => q.installed) ||
                !!entry?.installed

              return (
                <article
                  key={name}
                  className="panel flex flex-col gap-4"
                  aria-label={`Modelo ${name}`}
                >
                  <div className="flex items-start justify-between gap-3">
                    <div className="min-w-0">
                      <h2 className="text-base font-semibold">{info.title}</h2>
                      <p className="help mt-1">{info.description}</p>
                    </div>
                    <Badge variant={isModelInstalled ? 'secondary' : 'outline'} className="shrink-0">
                      {isModelInstalled ? t('model.installed') : t('model.not_installed')}
                    </Badge>
                  </div>

                  <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-muted-foreground">
                    <span>
                      {t('models.cpu_compat')}:{' '}
                      <strong className="font-medium text-foreground">{cpuStatus}</strong>
                    </span>
                    <span className="tabular-nums">
                      RAM (Q5.1): {q5Est.core[0]}–{q5Est.core[1]} GiB
                    </span>
                    {usedBytes > 0 && (
                      <span className="tabular-nums font-medium text-primary">
                        {size(usedBytes)}
                      </span>
                    )}
                  </div>

                  <div className="space-y-1.5">
                    <Rating label="Qualidade relativa" value={info.quality} />
                    <Rating label="Velocidade relativa" value={info.speed} />
                  </div>

                  {entry?.error && (
                    <p role="alert" className="text-destructive text-xs">
                      {entry.error}
                    </p>
                  )}

                  {/* Compact per-quantization table */}
                  <div className="rounded-lg border divide-y overflow-hidden">
                    {QUANTIZATION_SPECS.map((spec) => {
                      const qs = getQuantStatus(entry, spec.value)
                      const est = estimateForQuantization(name, false, spec.value)
                      const isDownloading =
                        system.operation === 'download' &&
                        progress?.type === 'download' &&
                        progress.model === name &&
                        (progress.quantization === spec.value ||
                          (!progress.quantization && spec.value === 'q8_0'))
                      const displayBytes =
                        qs && qs.bytes > 0
                          ? qs.bytes
                          : qs && qs.downloadBytes > 0
                            ? qs.downloadBytes
                            : est.diskBytes

                      return (
                        <div key={spec.value} className="px-3 py-2 text-xs space-y-2">
                          <div className="flex items-center gap-2">
                            <span
                              className="size-2 rounded-full shrink-0"
                              style={{ backgroundColor: `var(--quant-${spec.value})` }}
                            />
                            <span className="font-medium w-28 truncate">{t(spec.labelKey)}</span>
                            <span className="text-muted-foreground tabular-nums mr-auto">
                              {qs?.installed ? size(qs.bytes) : `~${size(displayBytes)}`}
                              {qs?.partial ? ` · ${t('model.partial')}` : ''}
                            </span>

                            {isDownloading ? (
                              <Button
                                variant="ghost"
                                size="sm"
                                className="h-7 px-2 text-xs"
                                onClick={() => void onCancel()}
                              >
                                <X className="size-3.5" />
                                {t('common.cancel')}
                              </Button>
                            ) : qs?.installed ? (
                              <>
                                <Badge variant="secondary" className="h-6 text-[10px] gap-1">
                                  <Check className="size-3" />
                                  {t('model.installed')}
                                </Badge>
                                <Button
                                  variant="ghost"
                                  size="icon"
                                  className="size-7 text-muted-foreground hover:text-destructive"
                                  aria-label={`${t('common.delete')} ${name} ${spec.codeLabel}`}
                                  disabled={busy}
                                  onClick={() => void onAction('delete', name, spec.value)}
                                >
                                  <Trash2 className="size-3.5" />
                                </Button>
                              </>
                            ) : (
                              <>
                                <Button
                                  variant="ghost"
                                  size="sm"
                                  className="h-7 px-2 text-[11px] text-muted-foreground"
                                  title={t('models.metadata_check')}
                                  disabled={busy}
                                  onClick={() => void onAction('metadata', name, spec.value)}
                                >
                                  {t('models.metadata_check')}
                                </Button>
                                <Button
                                  variant="outline"
                                  size="sm"
                                  className="h-7 px-2.5 text-xs"
                                  disabled={busy || !!entry?.error}
                                  onClick={() => void onAction('download', name, spec.value)}
                                >
                                  <Download className="size-3.5" />
                                  {qs?.partial ? 'Retomar' : t('model.download')}
                                </Button>
                              </>
                            )}
                          </div>

                          {isDownloading && (
                            <div className="space-y-1 pb-1">
                              <Progress
                                aria-label={`Download ${name} ${spec.codeLabel}`}
                                value={progress?.percent ?? null}
                              />
                              <p className="text-[11px] text-muted-foreground">
                                {progress?.message || t('transcription.stage_download')}
                                {progress?.percent != null ? ` · ${Math.round(progress.percent)}%` : ''}
                              </p>
                            </div>
                          )}
                        </div>
                      )
                    })}
                  </div>

                  <div className="flex items-center justify-between gap-2 pt-1">
                    <span className="text-[11px] text-muted-foreground">{info.use}</span>
                    <Button
                      variant="ghost"
                      size="sm"
                      aria-pressed={comparison.includes(name)}
                      disabled={!comparison.includes(name) && comparison.length === 3}
                      onClick={() => toggle(name)}
                    >
                      {comparison.includes(name) ? <Check /> : <GitCompareArrows />}
                      Comparar
                    </Button>
                  </div>
                </article>
              )
            })}
          </div>
        </TabsContent>

        <TabsContent value="compare" className="mt-5 space-y-5">
          <div className="panel space-y-4">
            <p className="text-sm">Selecione até três modelos para comparar lado a lado.</p>
            <div className="flex flex-wrap gap-2">
              {Object.entries(modelInfo).map(([name, m]) => (
                <Button
                  key={name}
                  variant={comparison.includes(name) ? 'default' : 'outline'}
                  size="sm"
                  aria-pressed={comparison.includes(name)}
                  disabled={!comparison.includes(name) && comparison.length >= 3}
                  onClick={() => toggle(name)}
                >
                  {m.title}
                </Button>
              ))}
            </div>
          </div>
          {comparison.length ? (
            <div className="overflow-x-auto rounded-xl border bg-card">
              <table className="comparison-table">
                <thead>
                  <tr>
                    <th>Característica</th>
                    {comparison.map((n) => (
                      <th key={n}>{modelInfo[n].title}</th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  <tr>
                    <th>Descrição</th>
                    {comparison.map((n) => (
                      <td key={n}>{modelInfo[n].description}</td>
                    ))}
                  </tr>
                  <tr>
                    <th>Qualidade relativa</th>
                    {comparison.map((n) => (
                      <td key={n}>
                        <Rating label="Qualidade" value={modelInfo[n].quality} />
                      </td>
                    ))}
                  </tr>
                  <tr>
                    <th>Velocidade relativa</th>
                    {comparison.map((n) => (
                      <td key={n}>
                        <Rating label="Velocidade" value={modelInfo[n].speed} />
                      </td>
                    ))}
                  </tr>
                  <tr>
                    <th>Disco (Q4 → F16)</th>
                    {comparison.map((n) => {
                      const q4 = estimateForQuantization(n, false, 'q4_0').diskBytes
                      const f16 = estimateForQuantization(n, false, 'f16').diskBytes
                      return (
                        <td key={n} className="tabular-nums">
                          {size(q4)} – {size(f16)}
                        </td>
                      )
                    })}
                  </tr>
                  <tr>
                    <th>RAM estimada (Q5.1)</th>
                    {comparison.map((n) => {
                      const est = estimateForQuantization(n, false, 'q5_1')
                      return (
                        <td key={n} className="tabular-nums">
                          {est.core[0]}–{est.core[1]} GiB (CPU)
                        </td>
                      )
                    })}
                  </tr>
                  <tr>
                    <th>Armazenado localmente</th>
                    {comparison.map((n) => (
                      <td key={n} className="tabular-nums">
                        {size(totalInstalledBytes(system.models.find((m) => m.name === n || m.id === n)))}
                      </td>
                    ))}
                  </tr>
                </tbody>
              </table>
            </div>
          ) : (
            <p className="panel help">Escolha os modelos acima.</p>
          )}
        </TabsContent>
      </Tabs>

      <div className="text-xs text-muted-foreground leading-relaxed space-y-2">
        <p>
          Referência de CPU baseada em Geekbench 6 multicore ({referenceDate}; {cpus.length} CPUs).
          {actual ? '' : ' Seu processador está fora da base comparativa.'}
        </p>
        <div className="flex flex-wrap gap-4">
          {actual && (
            <Button
              variant="link"
              size="sm"
              className="px-0"
              onClick={() => void window.api.openReference(cpuSource(actual.name))}
            >
              Fonte da referência de CPU
              <ExternalLink />
            </Button>
          )}
          <Button
            variant="link"
            size="sm"
            className="px-0"
            onClick={() => void window.api.openReference('https://github.com/openai/whisper')}
          >
            Documentação Whisper
            <ExternalLink />
          </Button>
          <Button
            variant="link"
            size="sm"
            className="px-0"
            onClick={() => void window.api.openReference('https://github.com/ggml-org/whisper.cpp')}
          >
            whisper.cpp / GGML
            <ExternalLink />
          </Button>
        </div>
      </div>
    </div>
  )
}
