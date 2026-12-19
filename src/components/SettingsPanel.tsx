import type { JSX } from 'react'
import { Check, FileJson, Globe, Info, RefreshCw } from 'lucide-react'
import { useI18n } from '../lib/i18n'
import { Badge } from './ui/badge'
import { Button } from './ui/button'

/** Crisp Idioma / Language card backed by embedded JSON + runtime `<data_dir>/locales/*.json`. */
export function SettingsPanel({
  onLocaleChanged
}: {
  onLocaleChanged?: (code: string) => void
}): JSX.Element {
  const { locale, locales, localesDir, t, setLocale, refreshLocales } = useI18n()

  async function selectLocale(code: string): Promise<void> {
    await setLocale(code)
    onLocaleChanged?.(code)
  }

  return (
    <section className="panel space-y-5" aria-label={t('settings.language')}>
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="space-y-1">
          <h2 className="font-semibold flex items-center gap-2">
            <Globe className="size-4 text-primary" />
            {t('settings.language')}
          </h2>
          <p className="help">{t('settings.language_desc')}</p>
        </div>
        <Button variant="outline" size="sm" onClick={() => void refreshLocales()}>
          <RefreshCw />
          {t('common.refresh')}
        </Button>
      </div>

      <div className="grid grid-cols-1 min-[720px]:grid-cols-2 gap-3">
        {locales.map((item) => {
          const active = item.code === locale
          const isCustom = !!item.custom || !!item.external
          return (
            <button
              key={item.code}
              type="button"
              aria-pressed={active}
              onClick={() => void selectLocale(item.code)}
              className={`flex items-center justify-between gap-3 rounded-xl border p-4 text-left transition-all cursor-pointer ${
                active
                  ? 'border-primary bg-accent/50 shadow-xs'
                  : 'bg-card hover:border-primary/40 hover:bg-muted/40'
              }`}
            >
              <div className="min-w-0 space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-medium text-sm truncate">{item.name}</span>
                  <Badge variant={isCustom ? 'default' : 'secondary'} className="text-[10px] gap-1">
                    {isCustom && <FileJson className="size-3" />}
                    {isCustom ? t('settings.locale_custom') : t('settings.locale_builtin')}
                  </Badge>
                </div>
                <p className="text-xs font-mono text-muted-foreground">{item.code}</p>
              </div>
              {active && (
                <span className="inline-flex size-6 items-center justify-center rounded-full bg-primary text-primary-foreground shrink-0">
                  <Check className="size-3.5" />
                </span>
              )}
            </button>
          )
        })}
      </div>

      <div className="rounded-xl border bg-muted/35 p-4 space-y-2 text-xs">
        <p className="font-medium flex items-center gap-2">
          <Info className="size-4 text-primary shrink-0" />
          {t('settings.locales_howto_title')}
        </p>
        <p className="text-muted-foreground leading-relaxed">{t('settings.locales_howto_body')}</p>
        {localesDir && (
          <p className="font-mono text-[11px] text-foreground break-all bg-background/70 rounded-lg border px-3 py-2">
            {t('settings.locales_hint', { path: localesDir })}
          </p>
        )}
      </div>
    </section>
  )
}
