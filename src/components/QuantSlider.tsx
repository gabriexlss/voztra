import { type CSSProperties, type JSX, type KeyboardEvent } from 'react'
import { ArrowRight, CheckCircle2, Download, HardDrive, Lock, MemoryStick, Sparkles } from 'lucide-react'
import {
  QUANTIZATION_SPECS,
  type ModelEntry,
  type ModelQuantization,
  type QuantizationStatus
} from '@/shared/types'
import { useI18n } from '../lib/i18n'
import { estimateForQuantization } from '../lib/requirements'
import { size } from '../lib/catalog'
import { Badge } from './ui/badge'

interface TierTheme {
  cssVar: string
  subtleLabel: string
}

const TIER_THEME: Record<ModelQuantization, TierTheme> = {
  q4_0: { cssVar: 'var(--quant-q4_0)', subtleLabel: '4-bit' },
  q5_0: { cssVar: 'var(--quant-q5_0)', subtleLabel: '5-bit' },
  q5_1: { cssVar: 'var(--quant-q5_1)', subtleLabel: '5.5-bit' },
  q8_0: { cssVar: 'var(--quant-q8_0)', subtleLabel: '8-bit' },
  f16: { cssVar: 'var(--quant-f16)', subtleLabel: '16-bit' }
}

function tierColor(q: ModelQuantization): string {
  return TIER_THEME[q].cssVar
}

function findQuantStatus(
  entry: ModelEntry | undefined,
  q: ModelQuantization
): QuantizationStatus | undefined {
  const list = entry?.quantizations ?? entry?.variants ?? []
  return list.find((item) => item.quantization === q)
}

export interface QuantSliderProps {
  model: string
  device: string
  value: ModelQuantization
  modelEntry?: ModelEntry
  disabled?: boolean
  locked?: boolean
  onChange: (quant: ModelQuantization) => void
  onOpenModels?: () => void
}

/**
 * Showpiece 5-stop precision/weight selector inspired by Claude Code / Codex Thinking Effort.
 * Ordered lightest (`q4_0`) to heaviest (`f16`) with sliding luminous pill, power ramp,
 * keyboard navigation, and live RAM/VRAM & download status readout.
 */
export function QuantSlider({
  model,
  device,
  value,
  modelEntry,
  disabled = false,
  locked = false,
  onChange,
  onOpenModels
}: QuantSliderProps): JSX.Element {
  const { t } = useI18n()
  const activeIndex = Math.max(
    0,
    QUANTIZATION_SPECS.findIndex((s) => s.value === value)
  )
  const activeSpec = QUANTIZATION_SPECS[activeIndex]
  const activeColor = tierColor(activeSpec.value)
  const isGpu = device !== 'cpu'
  const est = estimateForQuantization(model, isGpu, activeSpec.value)
  const activeStatus = findQuantStatus(modelEntry, activeSpec.value)
  const isInstalled = !!activeStatus?.installed
  const diskBytes =
    activeStatus && activeStatus.bytes > 0
      ? activeStatus.bytes
      : activeStatus && activeStatus.downloadBytes > 0
        ? activeStatus.downloadBytes
        : est.diskBytes

  function handleKeyDown(e: KeyboardEvent<HTMLDivElement>): void {
    if (disabled || locked) return
    let next = activeIndex
    if (e.key === 'ArrowRight' || e.key === 'ArrowUp') {
      next = Math.min(QUANTIZATION_SPECS.length - 1, activeIndex + 1)
    } else if (e.key === 'ArrowLeft' || e.key === 'ArrowDown') {
      next = Math.max(0, activeIndex - 1)
    } else if (e.key === 'Home') {
      next = 0
    } else if (e.key === 'End') {
      next = QUANTIZATION_SPECS.length - 1
    } else {
      return
    }
    e.preventDefault()
    if (next !== activeIndex) onChange(QUANTIZATION_SPECS[next].value)
  }

  const sliderStyle = {
    '--quant-color': activeColor
  } as CSSProperties

  return (
    <div className="space-y-2" style={sliderStyle}>
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Sparkles className="size-3.5 transition-colors duration-300" style={{ color: activeColor }} />
          <span className="text-xs font-medium text-foreground">{t('model.quant.label')}</span>
          {locked && (
            <Badge variant="outline" className="gap-1 py-0 text-[10px] text-muted-foreground">
              <Lock className="size-2.5" />
              {t('model.quant.locked')}
            </Badge>
          )}
        </div>
        <span
          className="text-[11px] font-medium tabular-nums transition-colors duration-300"
          style={{ color: activeColor }}
        >
          {t(activeSpec.labelKey)}
        </span>
      </div>

      {/* Recessed 5-stop track with sliding luminous pill */}
      <div className={`relative ${locked ? 'opacity-70' : ''}`}>
        <div
          role="radiogroup"
          aria-label={t('model.quant.label')}
          aria-disabled={disabled || locked}
          tabIndex={disabled || locked ? -1 : 0}
          onKeyDown={handleKeyDown}
          className="quant-slider-track focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
        >
          <div
            aria-hidden="true"
            className="quant-slider-pill"
            style={{ transform: `translateX(${activeIndex * 100}%)` }}
          >
            <div className="quant-slider-pill-bg" />
          </div>

          {QUANTIZATION_SPECS.map((spec, idx) => {
            const selected = idx === activeIndex
            const status = findQuantStatus(modelEntry, spec.value)
            const stopColor = tierColor(spec.value)
            return (
              <button
                key={spec.value}
                type="button"
                role="radio"
                aria-checked={selected}
                aria-label={`${t(spec.labelKey)}${status?.installed ? ` — ${t('model.quant.downloaded')}` : ''}`}
                disabled={disabled || locked}
                onClick={() => onChange(spec.value)}
                className={`quant-slider-stop focus-visible:outline-none ${
                  selected
                    ? 'font-semibold text-foreground'
                    : 'font-medium text-muted-foreground hover:text-foreground'
                }`}
              >
                <span className="flex items-center gap-1.5 text-xs tracking-tight leading-none">
                  <span>{t(spec.shortKey)}</span>
                  {status?.installed && (
                    <span
                      aria-hidden="true"
                      className={`size-1.5 rounded-full ${selected ? 'quant-slider-dot-pulse' : ''}`}
                      style={{ backgroundColor: stopColor }}
                    />
                  )}
                </span>
                <span className="text-[10px] leading-none opacity-75 tabular-nums">
                  {TIER_THEME[spec.value].subtleLabel}
                </span>
              </button>
            )
          })}
        </div>

        {/* Bottom progressive power/weight bar */}
        <div aria-hidden="true" className="quant-power-bar">
          {QUANTIZATION_SPECS.map((spec, idx) => {
            const lit = idx <= activeIndex
            const segColor = tierColor(spec.value)
            return (
              <div key={spec.value} className="quant-power-seg">
                <div
                  className="quant-power-fill"
                  style={{
                    width: lit ? '100%' : '0%',
                    backgroundColor: lit ? segColor : 'transparent',
                    boxShadow:
                      lit && idx === activeIndex ? `0 0 8px ${segColor}` : 'none'
                  }}
                />
              </div>
            )
          })}
        </div>

        {locked && (
          <div
            aria-hidden="true"
            className="pointer-events-none absolute inset-0 rounded-xl ring-1 ring-border/50"
          />
        )}
      </div>

      {/* Live readout card */}
      <div
        key={activeSpec.value}
        className="quant-readout flex flex-wrap items-center justify-between gap-3"
        style={{
          borderColor: `color-mix(in srgb, ${activeColor} 28%, var(--border))`
        }}
      >
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <span
              className="quant-readout-badge font-semibold"
              style={{ color: activeColor }}
            >
              {t(activeSpec.labelKey)}
            </span>
            <span className="text-muted-foreground">·</span>
            <span className="text-muted-foreground leading-snug">
              {t(activeSpec.descriptionKey)}
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-muted-foreground tabular-nums">
            <span className="inline-flex items-center gap-1">
              <MemoryStick className="size-3" style={{ color: activeColor }} />
              {isGpu
                ? t('model.quant.est_vram', { min: est.vram[0], rec: est.vram[1] })
                : t('model.quant.est_ram', { min: est.core[0], rec: est.core[1] })}
            </span>
            <span className="inline-flex items-center gap-1">
              <HardDrive className="size-3" />
              {t('model.quant.est_disk', { size: size(diskBytes) })}
            </span>
          </div>
        </div>

        {isInstalled ? (
          <Badge
            variant="secondary"
            className="gap-1.5 shrink-0 font-medium"
            style={{
              borderColor: `color-mix(in srgb, ${activeColor} 35%, transparent)`,
              color: activeColor
            }}
          >
            <CheckCircle2 className="size-3.5" />
            {t('model.quant.downloaded')}
            {activeStatus?.bytes ? ` · ${size(activeStatus.bytes)}` : ''}
          </Badge>
        ) : (
          <div className="flex items-center gap-2 shrink-0">
            <Badge variant="outline" className="gap-1 text-muted-foreground">
              <Download className="size-3" />
              {t('model.quant.not_downloaded')}
            </Badge>
            {onOpenModels && (
              <button
                type="button"
                onClick={onOpenModels}
                className="inline-flex items-center gap-1 text-[11px] font-medium hover:underline cursor-pointer"
                style={{ color: activeColor }}
              >
                {t('transcription.go_to_models')}
                <ArrowRight className="size-3" />
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  )
}
