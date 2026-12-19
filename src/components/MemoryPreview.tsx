import type { JSX } from 'react'
import { MemoryStick } from 'lucide-react'
import { resolveQuantization, type Metrics, type Options, type Snapshot } from '@/shared/types'
import { estimateForQuantization } from '../lib/requirements'
import { size } from '../lib/catalog'

/** Compact memory preview scaled to the selected `(model, quantization, device)`. */
export function MemoryPreview({
  system,
  options,
  metrics
}: {
  system: Snapshot
  options: Options
  metrics?: Metrics
}): JSX.Element {
  const quant = resolveQuantization(options)
  const gpu = options.device !== 'cpu'
  const r = estimateForQuantization(options.model, gpu, quant)
  const observed = system.observations.find(
    (o) =>
      o.model === options.model &&
      o.device === options.device &&
      o.computeType.toLowerCase() === quant.toLowerCase()
  )
  const available = metrics ? Math.max(0, metrics.totalRam - metrics.ram) / 1024 ** 3 : undefined
  const gpuMetrics = metrics?.gpus.find(
    (g) => `vulkan:${g.index}` === options.device || `cuda:${g.index}` === options.device || g.index === 0 && gpu
  )
  const selectedDevice = system.devices.find((d) => d.id === options.device)
  const vramFree = gpuMetrics
    ? Math.max(0, gpuMetrics.total - gpuMetrics.used)
    : selectedDevice?.vramFree

  return (
    <div className="rounded-lg bg-muted/60 p-4 text-xs space-y-3" aria-label="Prévia de memória">
      <div className="flex items-center gap-2 font-medium">
        <MemoryStick className="size-4 text-primary" />
        Memória prevista
        <span className="ml-auto text-muted-foreground tabular-nums">
          {options.model} · {quant.toUpperCase()}
        </span>
      </div>
      <div className="grid grid-cols-2 gap-4">
        <div>
          <span className="text-muted-foreground">
            {gpu ? 'VRAM estimada' : 'RAM do motor'}
          </span>
          <p className="mt-1 text-base font-semibold tabular-nums">
            {gpu ? `${r.vram[0]}–${r.vram[1]} GiB` : `${r.core[0]}–${r.core[1]} GiB`}
          </p>
        </div>
        <div>
          <span className="text-muted-foreground">
            {gpu ? 'VRAM livre aproximada' : 'RAM livre aproximada'}
          </span>
          <p className="mt-1 text-base font-semibold tabular-nums">
            {gpu
              ? vramFree != null
                ? size(vramFree)
                : 'Aguardando…'
              : available == null
                ? 'Aguardando…'
                : `${available.toFixed(1)} GiB`}
          </p>
        </div>
      </div>
      {observed && (
        <p>
          Pico de RAM medido nesta configuração: <strong>{size(observed.peakRam)}</strong>.
        </p>
      )}
      <p className="text-muted-foreground leading-relaxed">
        {system.loaded
          ? 'O modelo já está carregado; a memória livre não inclui o espaço ocupado por ele.'
          : available == null
            ? 'Aguardando medição do sistema.'
            : available >= r.core[1] + 1
              ? 'Há margem confortável para a faixa estimada.'
              : available < r.core[0]
                ? 'Memória livre abaixo da faixa estimada.'
                : 'Margem limitada para esta configuração.'}
      </p>
    </div>
  )
}
