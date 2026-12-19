import type { JSX } from 'react'
import { Cpu, ExternalLink, Gauge, Layers, Monitor, Zap } from 'lucide-react'
import type { ModelAction, Snapshot } from '@/shared/types'
import { useI18n } from '../../lib/i18n'
import { compareCpu, cpuSource, detectCpu, referenceDate, cpus } from '../../lib/requirements'
import { size } from '../../lib/catalog'
import { Badge } from '../ui/badge'
import { Button } from '../ui/button'

/** Vulkan Compute (NVIDIA + AMD + Intel) + CPU hardware inspection & local benchmark panel. */
export function CudaPanel({
  system,
  busy,
  onAction
}: {
  system: Snapshot
  busy: boolean
  onAction: (action: ModelAction) => Promise<void>
}): JSX.Element {
  const { t } = useI18n()
  const gpus = system.devices.filter((d) => d.kind === 'gpu' || d.id !== 'cpu')
  const actualCpu = detectCpu(system.cpuName)
  const canBenchmark = system.modelState === 'loaded' && !busy

  return (
    <div className="space-y-6">
      {/* Native Vulkan Compute banner */}
      <section className="panel border-primary/30 bg-accent/25">
        <div className="flex items-start gap-4">
          <div className="rounded-xl border border-primary/30 bg-card p-3 shrink-0">
            <Zap className="size-5 text-primary" />
          </div>
          <div className="space-y-1.5 min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="font-semibold text-sm">{t('gpu.vulkan_banner.title')}</h2>
              <Badge variant="secondary" className="text-[10px]">
                NVIDIA · AMD · Intel
              </Badge>
            </div>
            <p className="text-xs text-muted-foreground leading-relaxed">
              {t('gpu.vulkan_banner.body')}
            </p>
          </div>
        </div>
      </section>

      {/* Detected Vulkan GPUs & CPU */}
      <section className="panel space-y-4">
        <div className="flex items-center gap-2">
          <Layers className="size-4 text-primary" />
          <h2 className="font-semibold text-sm">{t('gpu.devices_title')}</h2>
        </div>

        <div className="grid grid-cols-1 min-[960px]:grid-cols-2 gap-4">
          {/* CPU Card */}
          <div className="rounded-xl border bg-muted/30 p-4 space-y-2">
            <div className="flex items-center justify-between gap-2">
              <span className="inline-flex items-center gap-2 font-medium text-sm">
                <Cpu className="size-4 text-primary" />
                CPU
              </span>
              <Badge variant="outline">
                {system.threads} threads
              </Badge>
            </div>
            <p className="text-sm font-medium break-words">
              {system.cpuName || t('common.loading')}
            </p>
            <p className="help tabular-nums">
              RAM: {size(system.totalRam)}
            </p>
            {actualCpu ? (
              <div className="pt-1 flex flex-wrap items-center justify-between gap-2 text-xs">
                <span className="text-muted-foreground">
                  {t('gpu.cpu_reference_title')}:{' '}
                  <strong className="text-foreground">
                    {compareCpu(system.cpuName, 'AMD Ryzen 5 3600', 'AMD Ryzen 5 5600')}
                  </strong>
                </span>
                <Button
                  variant="link"
                  size="sm"
                  className="h-auto p-0 text-xs"
                  onClick={() => void window.api.openReference(cpuSource(actualCpu.name))}
                >
                  Geekbench 6
                  <ExternalLink className="size-3" />
                </Button>
              </div>
            ) : (
              <p className="help">
                Base comparativa: {cpus.length} CPUs ({referenceDate}).
              </p>
            )}
          </div>

          {/* Vulkan GPU Cards or fallback */}
          {gpus.length > 0 ? (
            gpus.map((gpu) => (
              <div key={gpu.id} className="rounded-xl border bg-muted/30 p-4 space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-2 font-medium text-sm min-w-0">
                    <Monitor className="size-4 text-primary shrink-0" />
                    <span className="truncate">{gpu.name}</span>
                  </span>
                  <Badge variant="secondary" className="shrink-0">
                    {gpu.backend || 'Vulkan'}
                  </Badge>
                </div>
                <p className="help font-mono break-all">{gpu.id}</p>
                {gpu.vramTotal ? (
                  <p className="text-xs tabular-nums text-muted-foreground">
                    VRAM: <strong className="text-foreground">{size(gpu.vramTotal)}</strong>
                    {gpu.vramFree != null ? ` (${size(gpu.vramFree)} livre)` : ''}
                  </p>
                ) : (
                  <p className="help">VRAM indisponível via driver Vulkan.</p>
                )}
              </div>
            ))
          ) : (
            <div className="rounded-xl border border-dashed bg-muted/15 p-4 flex flex-col justify-center gap-1.5">
              <span className="inline-flex items-center gap-2 font-medium text-sm text-muted-foreground">
                <Monitor className="size-4" />
                {t('gpu.no_gpu_detected')}
              </span>
              <p className="help">{t('gpu.no_gpu_hint')}</p>
            </div>
          )}
        </div>
      </section>

      {/* Local Benchmark Runner */}
      <section className="panel space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="space-y-1">
            <h2 className="font-semibold text-sm flex items-center gap-2">
              <Gauge className="size-4 text-primary" />
              {t('gpu.benchmark.title')}
            </h2>
            <p className="help">{t('gpu.benchmark.desc')}</p>
          </div>
          <Button disabled={!canBenchmark} onClick={() => void onAction('benchmark')}>
            <Gauge />
            {t('gpu.benchmark.run')}
          </Button>
        </div>
        {system.modelState !== 'loaded' && (
          <p className="help">{t('gpu.benchmark.need_model')}</p>
        )}
      </section>

      {/* Observations Table */}
      <section className="panel space-y-4">
        <h2 className="font-semibold text-sm">{t('gpu.observations.title')}</h2>
        {system.observations.length > 0 ? (
          <div className="overflow-x-auto rounded-lg border">
            <table className="w-full text-xs text-left">
              <thead className="bg-muted/60 text-muted-foreground">
                <tr>
                  <th className="p-3 font-medium">Modelo</th>
                  <th className="p-3 font-medium">Dispositivo</th>
                  <th className="p-3 font-medium">Quantização</th>
                  <th className="p-3 font-medium">Pico RAM</th>
                  <th className="p-3 font-medium">Benchmark</th>
                  <th className="p-3 font-medium">Data</th>
                </tr>
              </thead>
              <tbody className="divide-y">
                {system.observations.map((o) => (
                  <tr key={`${o.model}:${o.device}:${o.computeType}`}>
                    <td className="p-3 font-medium">{o.model}</td>
                    <td className="p-3 font-mono">{o.device}</td>
                    <td className="p-3 uppercase">{o.computeType}</td>
                    <td className="p-3 tabular-nums">{size(o.peakRam)}</td>
                    <td className="p-3 tabular-nums">
                      {o.benchmark
                        ? `${o.benchmark.speed.toFixed(2)}× (${o.benchmark.elapsed.toFixed(1)}s)`
                        : '—'}
                    </td>
                    <td className="p-3 text-muted-foreground">
                      {o.date ? new Date(o.date).toLocaleString('pt-BR') : '—'}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <p className="help">{t('gpu.observations.empty')}</p>
        )}
      </section>
    </div>
  )
}
