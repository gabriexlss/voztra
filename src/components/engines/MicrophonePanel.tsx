import { useEffect, useState, type JSX } from 'react'
import { Mic, RefreshCw, Square } from 'lucide-react'
import { useI18n } from '../../lib/i18n'
import { Badge } from '../ui/badge'
import { Button } from '../ui/button'
import { Choice } from '../Choice'
import type { useMicrophone } from '../../hooks/useMicrophone'

export function MicrophonePanel({
  capture,
  busy
}: {
  capture: ReturnType<typeof useMicrophone>
  busy: boolean
}): JSX.Element {
  const { t } = useI18n()
  const [device, setDevice] = useState('')

  useEffect(() => {
    void capture.refreshDevices()
  }, [capture.refreshDevices, capture.recording])

  const items = [
    { value: '', label: t('transcription.mic_default') },
    ...capture.devices.map((d) => ({
      value: d.id,
      label: d.isDefault ? `${d.name} (${t('transcription.mic_default')})` : d.name
    }))
  ]

  return (
    <section className="panel mb-6 space-y-3">
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-sm font-semibold flex items-center gap-2">
          <Mic className="size-4 text-primary" />
          {t('transcription.mic_panel_title')}
        </h2>
        <div className="flex items-center gap-2">
          {capture.recording && (
            <Badge variant="destructive" className="gap-1.5 text-[10px] animate-pulse">
              <span className="size-1.5 rounded-full bg-current" />
              {t('transcription.live_badge')}
            </Badge>
          )}
          <Button
            variant="ghost"
            size="icon"
            className="size-7"
            aria-label={t('common.refresh')}
            disabled={capture.recording || capture.starting}
            onClick={() => void capture.refreshDevices()}
          >
            <RefreshCw className="size-3.5" />
          </Button>
        </div>
      </div>

      <div className="flex flex-wrap gap-3 items-end">
        <div className="flex-1 min-w-52">
          <Choice
            label="Dispositivo de entrada"
            value={device}
            disabled={busy || capture.starting || capture.recording}
            onChange={setDevice}
            items={items}
          />
        </div>
        {capture.recording ? (
          <Button variant="outline" onClick={() => void capture.finish()}>
            <Square />
            {t('transcription.finish_mic')}
          </Button>
        ) : (
          <Button disabled={busy || capture.starting} onClick={() => void capture.start(device)}>
            <Mic />
            {capture.starting ? t('common.loading') : t('shell.start_mic')}
          </Button>
        )}
      </div>

      <p className="help">{t('transcription.mic_native_hint')}</p>
      {capture.devices.length === 0 && (
        <p className="help text-muted-foreground">{t('transcription.no_microphones')}</p>
      )}
    </section>
  )
}
