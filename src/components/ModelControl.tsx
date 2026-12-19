import { useState, type JSX } from 'react'
import { Box, ChevronDown, LoaderCircle, Power, Settings2 } from 'lucide-react'
import type {
  Metrics,
  ModelAction,
  ModelQuantization,
  Options,
  Snapshot
} from '@/shared/types'
import { resolveQuantization } from '@/shared/types'
import { useI18n } from '../lib/i18n'
import { modelInfo, size } from '../lib/catalog'
import { Choice } from './Choice'
import { QuantSlider } from './QuantSlider'
import { MemoryPreview } from './MemoryPreview'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { Badge } from './ui/badge'
import { Switch } from './ui/switch'

/** Selecting options never downloads or loads automatically; manual Load/Unload only. */
export function ModelControl({
  system,
  options,
  running,
  metrics,
  compact = false,
  onChange,
  onAction,
  onSettings,
  onConfigure
}: {
  system: Snapshot
  compact?: boolean
  options: Options
  running: boolean
  metrics?: Metrics
  onChange: (options: Options) => void
  onAction: (action: ModelAction, name?: string, quantization?: ModelQuantization) => Promise<void>
  onSettings: () => void
  onConfigure: () => void
}): JSX.Element {
  const { t } = useI18n()
  const [expanded, setExpanded] = useState(true)
  const locked = system.modelState !== 'unloaded' || !!system.operation || running || !system.ready
  const transition =
    system.modelState === 'loading' ||
    system.modelState === 'unloading' ||
    !system.ready ||
    system.operation === 'load' ||
    system.operation === 'unload'
  const currentQuant = resolveQuantization(options)
  const modelEntry = system.models.find(
    (m) => m.name === options.model || m.id === options.model
  )
  const quantList = modelEntry?.quantizations ?? modelEntry?.variants ?? []
  const quantInstalled =
    quantList.length > 0
      ? !!quantList.find((q) => q.quantization === currentQuant)?.installed
      : !!modelEntry?.installed

  const update = (value: Partial<Options>): void => onChange({ ...options, ...value })

  // Built-in catalog models plus any custom imported GGML models from snapshot.
  const modelChoices = [
    ...Object.entries(modelInfo).map(([value, m]) => {
      const entry = system.models.find((s) => s.name === value || s.id === value)
      const qCount = (entry?.quantizations ?? entry?.variants ?? []).filter((q) => q.installed).length
      return {
        value,
        label: m.title,
        description: entry?.installed
          ? qCount > 0
            ? `${qCount} ${qCount === 1 ? 'quantização instalada' : 'quantizações instaladas'}`
            : t('model.installed')
          : t('model.not_installed')
      }
    }),
    ...system.models
      .filter((m) => m.custom || !(m.name in modelInfo))
      .map((m) => ({
        value: m.id || m.name,
        label: m.name,
        description: m.custom ? 'Modelo local personalizado' : t('model.installed')
      }))
  ]

  const deviceChoices = (system.devices.length ? system.devices : [{ id: 'cpu', name: 'CPU', computeTypes: [] }]).map(
    (d) => {
      const isVulkan = d.backend?.toLowerCase() === 'vulkan' || d.kind === 'gpu'
      const vramLabel = d.vramTotal ? ` · ${size(d.vramTotal)} VRAM` : ''
      const freeLabel = d.vramFree ? ` (${size(d.vramFree)} livre)` : ''
      return {
        value: d.id,
        label: d.id === 'cpu' ? 'CPU' : `${d.name}${vramLabel}`,
        description: isVulkan
          ? `Vulkan Compute${vramLabel}${freeLabel}`
          : d.name || system.cpuName
      }
    }
  )

  const stateLabels: Record<Snapshot['modelState'], string> = {
    unloaded: t('status.model_unloaded'),
    loading: t('status.model_loading'),
    loaded: running ? t('shell.busy') : t('status.model_loaded'),
    unloading: t('status.model_unloading')
  }

  const loadedTitle = system.loaded
    ? modelInfo[system.loaded.model]?.title ?? system.loaded.model
    : ''
  const loadedQuant = system.loaded ? resolveQuantization(system.loaded).toUpperCase() : ''

  return (
    <section className="panel" aria-label={t('transcription.model_label')}>
      <div className="flex flex-wrap items-center gap-3">
        <div className="rounded-lg border p-2.5">
          {transition ? (
            <LoaderCircle className="size-5 animate-spin text-primary" />
          ) : (
            <Box className="size-5 text-primary" />
          )}
        </div>
        <div className="mr-auto min-w-0">
          <p className="text-xs text-muted-foreground">{t('transcription.model_label')}</p>
          <h2 className="font-semibold truncate">
            {system.loaded
              ? `${loadedTitle} · ${loadedQuant}`
              : 'Carregue um modelo para começar'}
          </h2>
        </div>
        <Badge variant={system.modelState === 'loaded' ? 'default' : 'secondary'}>
          {!system.ready ? t('shell.connecting') : stateLabels[system.modelState]}
        </Badge>
        {system.modelState === 'loaded' ? (
          <Button
            variant="outline"
            disabled={running || !!system.operation}
            onClick={() => void onAction('unload')}
          >
            {system.modelState === 'loaded' && !system.operation ? (
              <Power />
            ) : (
              <LoaderCircle className="animate-spin" />
            )}
            {t('model.unload')}
          </Button>
        ) : (
          <Button
            disabled={!quantInstalled || locked}
            onClick={async () => {
              await onAction('load', options.model, currentQuant)
              setExpanded(false)
            }}
          >
            {system.modelState === 'loading' || system.operation === 'load' ? (
              <LoaderCircle className="animate-spin" />
            ) : (
              <Power />
            )}
            {t('model.load')}
          </Button>
        )}
        <Button
          variant="ghost"
          size="icon"
          aria-label="Ajustar modelo"
          aria-expanded={expanded && !compact}
          onClick={() => (compact ? onConfigure() : setExpanded(!expanded))}
        >
          <ChevronDown className={expanded && !compact ? 'rotate-180' : ''} />
        </Button>
      </div>

      {expanded && !compact && (
        <div className="mt-5 space-y-5 animate-in fade-in-0 duration-150">
          {/* Model, Device (Vulkan/CPU), Threads */}
          <div className="grid grid-cols-1 min-[900px]:grid-cols-[1.1fr_1.4fr_120px] gap-4">
            <Choice
              label={t('transcription.model_label')}
              value={options.model}
              disabled={locked}
              onChange={(model) => update({ model })}
              items={modelChoices}
            />
            <Choice
              label={t('transcription.device_label')}
              value={options.device}
              disabled={locked}
              onChange={(value) => update({ device: value })}
              items={deviceChoices}
            />
            <div className="space-y-2">
              <label className="text-xs text-muted-foreground font-medium" htmlFor="threads">
                {t('settings.threads')}
              </label>
              <Input
                id="threads"
                type="number"
                min={1}
                max={Math.max(1, system.threads)}
                value={options.threads}
                disabled={locked}
                onChange={(e) =>
                  update({
                    threads: Math.max(1, Math.min(Math.max(1, system.threads), Number(e.target.value) || 1))
                  })
                }
              />
            </div>
          </div>

          {/* Showpiece animated 5-stop QuantSlider */}
          <QuantSlider
            model={options.model}
            device={options.device}
            value={currentQuant}
            modelEntry={modelEntry}
            disabled={!system.ready}
            locked={locked}
            onChange={(quant) => update({ quantization: quant, computeType: quant })}
            onOpenModels={onSettings}
          />

          {/* Language & VAD stay editable even when the model is loaded */}
          <div className="grid grid-cols-1 min-[800px]:grid-cols-2 gap-4 items-center rounded-xl border bg-muted/25 px-4 py-3">
            <Choice
              label={t('transcription.language_label')}
              value={options.language}
              disabled={running}
              onChange={(language) => update({ language })}
              items={[
                ['auto', 'Detectar automaticamente'],
                ['pt', 'Português'],
                ['en', 'Inglês'],
                ['es', 'Espanhol'],
                ['fr', 'Francês'],
                ['de', 'Alemão'],
                ['it', 'Italiano'],
                ['ja', 'Japonês'],
                ['zh', 'Chinês']
              ].map(([value, label]) => ({ value, label }))}
            />
            <div className="flex items-center justify-between gap-4 pt-2 min-[800px]:pt-5">
              <label htmlFor="vad-inline" className="text-xs font-medium leading-tight">
                {t('settings.vad')}
                <span className="block text-[11px] font-normal text-muted-foreground mt-0.5">
                  Ignora trechos de silêncio durante a transcrição.
                </span>
              </label>
              <Switch
                id="vad-inline"
                checked={options.vad}
                disabled={running}
                onCheckedChange={(vad) => update({ vad })}
              />
            </div>
          </div>

          <MemoryPreview system={system} options={options} metrics={metrics} />

          <div className="flex flex-wrap items-center justify-between gap-4">
            <p className="help">
              {system.loaded
                ? t('transcription.model_locked_hint')
                : 'Baixar ocupa disco. Carregar prepara a RAM/VRAM, sempre manualmente.'}
            </p>
            <Button variant="ghost" size="sm" onClick={onSettings}>
              <Settings2 />
              {t('nav.models')}
            </Button>
          </div>
        </div>
      )}
    </section>
  )
}
