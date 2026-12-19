/** Zero-flicker JSON i18n provider synced live with Tauri's `i18n_snapshot` / `set_locale`. */
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type JSX,
  type ReactNode
} from 'react'
import ptBrRaw from '../../assets/locales/pt-BR.json'
import enUsRaw from '../../assets/locales/en-US.json'
import type { I18nPayload, LocaleInfo } from '@/shared/types'

type RawCatalog = Record<string, string | { code?: string; name?: string }>

function extractStrings(raw: RawCatalog): Record<string, string> {
  const out: Record<string, string> = {}
  for (const [key, value] of Object.entries(raw)) {
    if (key !== '_meta' && typeof value === 'string') out[key] = value
  }
  return out
}

const EMBEDDED_PT_BR = extractStrings(ptBrRaw as RawCatalog)
const EMBEDDED_EN_US = extractStrings(enUsRaw as RawCatalog)

const BUILTIN_LOCALES: LocaleInfo[] = [
  { code: 'pt-BR', name: 'Português (Brasil)', custom: false },
  { code: 'en-US', name: 'English (US)', custom: false }
]

const STORAGE_KEY = 'voztra.locale'

function readSavedLocale(): string {
  try {
    const saved = localStorage.getItem(STORAGE_KEY)
    if (saved) return saved
  } catch {
    /* ignore storage failures */
  }
  return 'pt-BR'
}

function embeddedStringsFor(code: string): Record<string, string> {
  return code === 'en-US' ? EMBEDDED_EN_US : EMBEDDED_PT_BR
}

function interpolate(template: string, vars?: Record<string, string | number>): string {
  if (!vars || !template.includes('{')) return template
  return template.replace(/\{([^}]+)\}/g, (match, token: string) =>
    token in vars ? String(vars[token]) : match
  )
}

export interface I18nContextValue {
  locale: string
  locales: LocaleInfo[]
  localesDir: string
  t: (key: string, vars?: Record<string, string | number>) => string
  setLocale: (code: string) => Promise<void>
  refreshLocales: () => Promise<void>
}

const I18nContext = createContext<I18nContextValue | null>(null)

export function I18nProvider({ children }: { children: ReactNode }): JSX.Element {
  const initialLocale = readSavedLocale()
  const [locale, setLocaleState] = useState<string>(initialLocale)
  const [locales, setLocales] = useState<LocaleInfo[]>(BUILTIN_LOCALES)
  const [strings, setStrings] = useState<Record<string, string>>(() =>
    embeddedStringsFor(initialLocale)
  )
  const [localesDir, setLocalesDir] = useState<string>('')

  const applyPayload = useCallback((payload: I18nPayload) => {
    setLocaleState(payload.locale)
    setLocales(payload.locales?.length ? payload.locales : BUILTIN_LOCALES)
    setStrings(payload.strings ?? embeddedStringsFor(payload.locale))
    if (payload.localesDir !== undefined) setLocalesDir(payload.localesDir)
    document.documentElement.lang = payload.locale
    try {
      localStorage.setItem(STORAGE_KEY, payload.locale)
    } catch {
      /* ignore */
    }
  }, [])

  const refreshLocales = useCallback(async () => {
    try {
      const payload = await window.api.i18nSnapshot()
      if (payload && payload.locale) applyPayload(payload)
    } catch {
      /* Running without Tauri backend or still initializing; keep embedded strings. */
    }
  }, [applyPayload])

  useEffect(() => {
    document.documentElement.lang = initialLocale
    void refreshLocales()
  }, [initialLocale, refreshLocales])

  const setLocale = useCallback(
    async (code: string) => {
      // Optimistically swap embedded catalogs for instant feedback.
      if (code === 'pt-BR' || code === 'en-US') {
        setLocaleState(code)
        setStrings(embeddedStringsFor(code))
        document.documentElement.lang = code
      }
      try {
        localStorage.setItem(STORAGE_KEY, code)
      } catch {
        /* ignore */
      }
      try {
        const payload = await window.api.setLocale(code)
        if (payload && payload.locale) applyPayload(payload)
      } catch {
        /* Keep embedded fallback if backend unavailable. */
      }
    },
    [applyPayload]
  )

  const t = useCallback(
    (key: string, vars?: Record<string, string | number>): string => {
      const template =
        strings[key] ?? EMBEDDED_EN_US[key] ?? EMBEDDED_PT_BR[key] ?? key
      return interpolate(template, vars)
    },
    [strings]
  )

  const value = useMemo<I18nContextValue>(
    () => ({ locale, locales, localesDir, t, setLocale, refreshLocales }),
    [locale, locales, localesDir, t, setLocale, refreshLocales]
  )

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>
}

export function useI18n(): I18nContextValue {
  const ctx = useContext(I18nContext)
  if (!ctx) {
    // Graceful fallback if rendered outside provider.
    return {
      locale: 'pt-BR',
      locales: BUILTIN_LOCALES,
      localesDir: '',
      t: (key, vars) => interpolate(EMBEDDED_PT_BR[key] ?? key, vars),
      setLocale: async () => {},
      refreshLocales: async () => {}
    }
  }
  return ctx
}
