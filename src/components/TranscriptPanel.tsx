import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type JSX,
  type KeyboardEvent as ReactKeyboardEvent
} from 'react'
import {
  AudioLines,
  CaseSensitive,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Redo2,
  Regex,
  Replace,
  ReplaceAll,
  Search,
  Undo2,
  WholeWord,
  X
} from 'lucide-react'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { Textarea } from './ui/textarea'
import { Badge } from './ui/badge'
import { Tooltip, TooltipContent, TooltipTrigger } from './ui/tooltip'
import { useI18n } from '@/lib/i18n'
import {
  DEFAULT_SEARCH_OPTIONS,
  findMatches,
  replaceAllMatches,
  replaceOneMatch,
  splitTextByMatches,
  wrapMatchIndex,
  type SearchMatch,
  type SearchOptions
} from '@/lib/transcriptSearch'
import type { Job, Segment } from '@/shared/types'

type ViewMode = 'segments' | 'continuous'

const formatTime = (seconds: number): string =>
  `${Math.floor(seconds / 60)
    .toString()
    .padStart(2, '0')}:${Math.floor(seconds % 60)
    .toString()
    .padStart(2, '0')}`

interface Props {
  job?: Job
  onEdit: (index: number, text: string) => void
  onReplaceSegments?: (segments: Segment[]) => void
  onUndo?: () => boolean
  onRedo?: () => boolean
  canUndo?: boolean
  canRedo?: boolean
  hasDraft?: boolean
  onExport: (format: string) => Promise<void>
}

function isImeConfirming(event: { isComposing: boolean; keyCode: number }): boolean {
  return event.isComposing || event.keyCode === 229
}

function prefersReducedMotion(): boolean {
  return (
    typeof window !== 'undefined' &&
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-reduced-motion: reduce)').matches
  )
}

/** Transcript viewer/editor with Find & Replace, continuous/segment views, and Undo/Redo. */
export function TranscriptPanel({
  job,
  onEdit,
  onReplaceSegments,
  onUndo,
  onRedo,
  canUndo = false,
  canRedo = false,
  hasDraft = false,
  onExport
}: Props): JSX.Element {
  const { t } = useI18n()
  const panelRef = useRef<HTMLElement>(null)
  const findInputRef = useRef<HTMLInputElement>(null)
  const replaceInputRef = useRef<HTMLInputElement>(null)
  const textareaRefs = useRef(new Map<number, HTMLTextAreaElement>())
  const pendingFocusSegment = useRef<number | null>(null)
  const scrollTickRef = useRef(0)

  const [viewMode, setViewMode] = useState<ViewMode>('segments')
  const [findOpen, setFindOpen] = useState(false)
  const [replaceOpen, setReplaceOpen] = useState(false)
  const [query, setQuery] = useState('')
  const [replacement, setReplacement] = useState('')
  const [options, setOptions] = useState<SearchOptions>(DEFAULT_SEARCH_OPTIONS)
  const [activeMatchRaw, setActiveMatchRaw] = useState(0)
  const [scrollTick, setScrollTick] = useState(0)
  const [editingSegment, setEditingSegment] = useState<number | null>(null)
  const [statusMessage, setStatusMessage] = useState('')

  const segments = job?.segments ?? []
  const hasSegments = segments.length > 0
  const readOnly = job?.status === 'running' || job?.status === 'queued'
  const jobId = job?.id

  // Reset transient editing state when switching jobs.
  useEffect(() => {
    setEditingSegment(null)
    setActiveMatchRaw(0)
    setStatusMessage('')
  }, [jobId])

  const searchResult = useMemo(() => {
    if (!findOpen || !query || !hasSegments) {
      return { matches: [] as SearchMatch[], error: null, truncated: false }
    }
    return findMatches(segments, query, options)
  }, [findOpen, query, hasSegments, segments, options])

  const { matches } = searchResult
  const activeMatchIndex =
    matches.length === 0 ? 0 : Math.min(Math.max(0, activeMatchRaw), matches.length - 1)
  const activeMatch = matches.length > 0 ? matches[activeMatchIndex] : undefined

  const matchesBySegment = useMemo(() => {
    const map = new Map<number, Array<{ match: SearchMatch; globalIndex: number }>>()
    for (let i = 0; i < matches.length; i++) {
      const match = matches[i]
      const list = map.get(match.segmentIndex)
      if (list) list.push({ match, globalIndex: i })
      else map.set(match.segmentIndex, [{ match, globalIndex: i }])
    }
    return map
  }, [matches])

  const shouldHighlight = findOpen && query.length > 0 && !searchResult.error && matches.length > 0

  const requestScrollToActive = useCallback(() => {
    scrollTickRef.current += 1
    setScrollTick(scrollTickRef.current)
  }, [])

  // Scroll active match into view whenever user navigates or changes query/view mode.
  useEffect(() => {
    if (!shouldHighlight || !panelRef.current) return
    const target = panelRef.current.querySelector<HTMLElement>('[data-active-match="true"]')
    if (target) {
      target.scrollIntoView({
        block: 'center',
        inline: 'nearest',
        behavior: prefersReducedMotion() ? 'auto' : 'smooth'
      })
    }
  }, [shouldHighlight, activeMatchIndex, scrollTick, viewMode, editingSegment])

  // Focus textarea when user clicks a highlighted segment to edit it.
  useEffect(() => {
    if (editingSegment === null || pendingFocusSegment.current !== editingSegment) return
    pendingFocusSegment.current = null
    const el = textareaRefs.current.get(editingSegment)
    if (!el) return
    el.focus()
    if (activeMatch && activeMatch.segmentIndex === editingSegment) {
      el.setSelectionRange(activeMatch.start, activeMatch.end)
    }
  }, [editingSegment, activeMatch])

  const openFind = useCallback((withReplace: boolean) => {
    setFindOpen(true)
    if (withReplace) setReplaceOpen(true)
    window.requestAnimationFrame(() => {
      if (withReplace && findInputRef.current?.value) {
        replaceInputRef.current?.focus()
        replaceInputRef.current?.select()
      } else {
        findInputRef.current?.focus()
        findInputRef.current?.select()
      }
    })
  }, [])

  const closeFind = useCallback(() => {
    setFindOpen(false)
    setEditingSegment(null)
    window.requestAnimationFrame(() => {
      panelRef.current?.focus()
    })
  }, [])

  const navigateMatch = useCallback(
    (delta: number) => {
      if (matches.length === 0) return
      setEditingSegment(null)
      setActiveMatchRaw((prev) => wrapMatchIndex(prev + delta, matches.length))
      requestScrollToActive()
    },
    [matches.length, requestScrollToActive]
  )

  const applyReplaceSegments = useCallback(
    (nextSegments: Segment[]) => {
      if (onReplaceSegments) {
        onReplaceSegments(nextSegments)
        return
      }
      // Fallback if parent only provides per-segment onEdit.
      nextSegments.forEach((seg, idx) => {
        if (seg.text !== segments[idx]?.text) {
          onEdit(idx, seg.text)
        }
      })
    },
    [onReplaceSegments, onEdit, segments]
  )

  const handleReplaceOne = useCallback(() => {
    if (readOnly || !activeMatch || searchResult.error) return
    const result = replaceOneMatch(segments, activeMatch, replacement, query, options)
    if (result.error) return
    setEditingSegment(null)
    if (result.replacedCount > 0) {
      applyReplaceSegments(result.segments)
      setStatusMessage(t('find_replace.replaced_one'))
    }
    setActiveMatchRaw(result.nextActiveIndex)
    requestScrollToActive()
  }, [
    readOnly,
    activeMatch,
    searchResult.error,
    segments,
    replacement,
    query,
    options,
    applyReplaceSegments,
    requestScrollToActive,
    t
  ])

  const handleReplaceAll = useCallback(() => {
    if (readOnly || matches.length === 0 || searchResult.error) return
    const result = replaceAllMatches(segments, query, replacement, options)
    if (result.error || result.replacedCount === 0) return
    setEditingSegment(null)
    applyReplaceSegments(result.segments)
    setActiveMatchRaw(0)
    setStatusMessage(
      result.replacedCount === 1
        ? t('find_replace.replaced_one')
        : t('find_replace.replaced_many', { count: result.replacedCount })
    )
  }, [
    readOnly,
    matches.length,
    searchResult.error,
    segments,
    query,
    replacement,
    options,
    applyReplaceSegments,
    t
  ])

  const handleUndo = useCallback(() => {
    if (readOnly || !onUndo) return
    if (onUndo()) {
      setStatusMessage(t('find_replace.undo_done'))
    }
  }, [readOnly, onUndo, t])

  const handleRedo = useCallback(() => {
    if (readOnly || !onRedo) return
    if (onRedo()) {
      setStatusMessage(t('find_replace.redo_done'))
    }
  }, [readOnly, onRedo, t])

  // Global Ctrl/Cmd+F and Ctrl/Cmd+H shortcuts when TranscriptPanel is active with segments.
  useEffect(() => {
    if (!hasSegments) return
    const onWindowKeyDown = (event: KeyboardEvent): void => {
      if (event.defaultPrevented) return
      if (document.querySelector('[role="dialog"]')) return
      const mod = event.ctrlKey || event.metaKey
      if (!mod || event.altKey) return
      const key = event.key.toLowerCase()
      if (key === 'f' && !event.shiftKey) {
        event.preventDefault()
        openFind(false)
      } else if (key === 'h' && !event.shiftKey) {
        event.preventDefault()
        openFind(true)
      }
    }
    window.addEventListener('keydown', onWindowKeyDown)
    return () => window.removeEventListener('keydown', onWindowKeyDown)
  }, [hasSegments, openFind])

  const handlePanelKeyDown = (event: ReactKeyboardEvent<HTMLElement>): void => {
    if (event.key === 'Escape' && findOpen) {
      event.preventDefault()
      event.stopPropagation()
      closeFind()
      return
    }

    const mod = event.ctrlKey || event.metaKey
    if (!mod || event.altKey || readOnly) return

    const target = event.target as HTMLElement | null
    // Let native browser undo/redo work inside the Find and Replace inputs.
    if (target === findInputRef.current || target === replaceInputRef.current) {
      return
    }

    const key = event.key.toLowerCase()
    if (key === 'z' && !event.shiftKey) {
      if (canUndo && onUndo) {
        event.preventDefault()
        handleUndo()
      }
    } else if ((key === 'z' && event.shiftKey) || (key === 'y' && !event.shiftKey)) {
      if (canRedo && onRedo) {
        event.preventDefault()
        handleRedo()
      }
    }
  }

  const handleFindInputKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>): void => {
    if (event.key === 'Enter') {
      event.preventDefault()
      if (isImeConfirming(event.nativeEvent)) return
      navigateMatch(event.shiftKey ? -1 : 1)
    } else if (event.key === 'Escape') {
      event.preventDefault()
      event.stopPropagation()
      closeFind()
    }
  }

  const handleReplaceInputKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>): void => {
    if (event.key === 'Enter') {
      event.preventDefault()
      if (isImeConfirming(event.nativeEvent)) return
      handleReplaceOne()
    } else if (event.key === 'Escape') {
      event.preventDefault()
      event.stopPropagation()
      closeFind()
    }
  }

  const matchCountLabel = useMemo(() => {
    if (!query || searchResult.error) return ''
    if (matches.length === 0) return t('find_replace.count_empty')
    return searchResult.truncated
      ? t('find_replace.count_truncated', {
          current: activeMatchIndex + 1,
          total: matches.length
        })
      : t('find_replace.count', {
          current: activeMatchIndex + 1,
          total: matches.length
        })
  }, [query, searchResult.error, searchResult.truncated, matches.length, activeMatchIndex, t])

  const enterEditSegment = (index: number): void => {
    if (readOnly) return
    pendingFocusSegment.current = index
    setEditingSegment(index)
  }

  const renderHighlightedText = (segmentIndex: number, text: string): JSX.Element[] => {
    const segMatches = matchesBySegment.get(segmentIndex) ?? []
    const parts = splitTextByMatches(text, segMatches)
    return parts.map((part, partIdx) => {
      if (!part.isMatch) {
        return <span key={partIdx}>{part.text}</span>
      }
      const isActive = part.matchIndex === activeMatchIndex
      return (
        <mark
          key={`${partIdx}-${part.matchIndex}`}
          data-active-match={isActive ? 'true' : undefined}
          className={isActive ? 'transcript-match transcript-match-active' : 'transcript-match'}
          onClick={(e) => {
            if (viewMode === 'continuous') {
              e.stopPropagation()
              setActiveMatchRaw(part.matchIndex)
              requestScrollToActive()
            }
          }}
        >
          {part.text}
        </mark>
      )
    })
  }

  return (
    <section
      ref={panelRef}
      tabIndex={-1}
      onKeyDown={handlePanelKeyDown}
      className="panel transcript outline-none"
    >
      <div className="section-heading">
        <div>
          <div className="eyebrow">RESULTADO</div>
          <div className="flex items-center gap-2">
            <h2>Transcrição</h2>
            {hasDraft && (
              <Badge variant="secondary" className="text-[11px]">
                {t('transcription.draft_badge')}
              </Badge>
            )}
          </div>
        </div>
        <div className="exports">
          {['txt', 'srt', 'vtt', 'json'].map((format) => (
            <Button
              variant="outline"
              size="sm"
              key={format}
              disabled={!hasSegments}
              onClick={() => onExport(format)}
            >
              {format.toUpperCase()}
            </Button>
          ))}
        </div>
      </div>

      {job && (
        <p className="transcript-name">
          {job.displayName || job.file.name}{' '}
          <span>
            · {job.options.model} · {job.options.device}
          </span>
        </p>
      )}

      {hasSegments && (
        <div
          className="transcript-tools"
          role="toolbar"
          aria-label={t('find_replace.toolbar_label')}
        >
          <div
            role="group"
            aria-label={t('find_replace.view_mode_label')}
            className="inline-flex items-center rounded-md border bg-muted/40 p-0.5"
          >
            <Button
              type="button"
              variant={viewMode === 'segments' ? 'secondary' : 'ghost'}
              size="xs"
              aria-pressed={viewMode === 'segments'}
              onClick={() => setViewMode('segments')}
            >
              {t('find_replace.view_segments')}
            </Button>
            <Button
              type="button"
              variant={viewMode === 'continuous' ? 'secondary' : 'ghost'}
              size="xs"
              aria-pressed={viewMode === 'continuous'}
              onClick={() => {
                setEditingSegment(null)
                setViewMode('continuous')
              }}
            >
              {t('find_replace.view_continuous')}
            </Button>
          </div>

          <div className="flex items-center gap-1">
            {onUndo && onRedo && (
              <div
                role="group"
                aria-label={t('find_replace.history_group_label')}
                className="flex items-center gap-1"
              >
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t('find_replace.undo')}
                      disabled={!canUndo || readOnly}
                      onClick={handleUndo}
                    >
                      <Undo2 className="size-4" />
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent>{t('find_replace.undo')} (Ctrl+Z)</TooltipContent>
                </Tooltip>
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t('find_replace.redo')}
                      disabled={!canRedo || readOnly}
                      onClick={handleRedo}
                    >
                      <Redo2 className="size-4" />
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent>{t('find_replace.redo')} (Ctrl+Y)</TooltipContent>
                </Tooltip>
              </div>
            )}

            <span
              role="separator"
              aria-orientation="vertical"
              className="mx-1 h-4 w-px border-l border-border"
            />

            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  type="button"
                  variant={findOpen ? 'secondary' : 'ghost'}
                  size="sm"
                  aria-expanded={findOpen}
                  aria-label={t('find_replace.open_replace')}
                  onClick={() => (findOpen ? closeFind() : openFind(false))}
                >
                  <Search className="size-3.5" />
                  <span className="hidden sm:inline">{t('find_replace.open')}</span>
                </Button>
              </TooltipTrigger>
              <TooltipContent>
                {t('find_replace.open')} (Ctrl+F) · {t('find_replace.open_replace')} (Ctrl+H)
              </TooltipContent>
            </Tooltip>
          </div>
        </div>
      )}

      {findOpen && hasSegments && (
        <div
          className="find-replace-bar"
          role="region"
          aria-label={t('find_replace.toolbar_label')}
        >
          <div className="find-replace-row">
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t('find_replace.toggle_replace')}
              aria-expanded={replaceOpen}
              onClick={() => setReplaceOpen((v) => !v)}
            >
              {replaceOpen ? (
                <ChevronDown className="size-3.5" />
              ) : (
                <ChevronRight className="size-3.5" />
              )}
            </Button>

            <Input
              ref={findInputRef}
              type="search"
              value={query}
              aria-label={t('find_replace.find_label')}
              aria-invalid={!!searchResult.error}
              placeholder={t('find_replace.find_placeholder')}
              className="h-8 flex-1 min-w-[160px] text-xs bg-background"
              onChange={(e) => {
                setQuery(e.target.value)
                setActiveMatchRaw(0)
                setEditingSegment(null)
              }}
              onKeyDown={handleFindInputKeyDown}
            />

            <div
              role="group"
              aria-label={t('find_replace.options_group_label')}
              className="flex items-center gap-0.5"
            >
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-xs"
                    className="find-option-toggle"
                    aria-label={t('find_replace.match_case')}
                    aria-pressed={options.caseSensitive}
                    onClick={() => {
                      setOptions((o) => ({ ...o, caseSensitive: !o.caseSensitive }))
                      setActiveMatchRaw(0)
                    }}
                  >
                    <CaseSensitive className="size-3.5" />
                  </Button>
                </TooltipTrigger>
                <TooltipContent>{t('find_replace.match_case')}</TooltipContent>
              </Tooltip>

              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-xs"
                    className="find-option-toggle"
                    aria-label={t('find_replace.whole_word')}
                    aria-pressed={options.wholeWord}
                    onClick={() => {
                      setOptions((o) => ({ ...o, wholeWord: !o.wholeWord }))
                      setActiveMatchRaw(0)
                    }}
                  >
                    <WholeWord className="size-3.5" />
                  </Button>
                </TooltipTrigger>
                <TooltipContent>{t('find_replace.whole_word')}</TooltipContent>
              </Tooltip>

              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-xs"
                    className="find-option-toggle"
                    aria-label={t('find_replace.regex')}
                    aria-pressed={options.regex}
                    onClick={() => {
                      setOptions((o) => ({ ...o, regex: !o.regex }))
                      setActiveMatchRaw(0)
                    }}
                  >
                    <Regex className="size-3.5" />
                  </Button>
                </TooltipTrigger>
                <TooltipContent>{t('find_replace.regex')}</TooltipContent>
              </Tooltip>
            </div>

            {matchCountLabel && (
              <span
                className="text-xs text-muted-foreground tabular-nums px-1.5 min-w-[68px] text-center"
                aria-live="polite"
              >
                {matchCountLabel}
              </span>
            )}

            <div
              role="group"
              aria-label={t('find_replace.nav_group_label')}
              className="flex items-center gap-0.5"
            >
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                aria-label={t('find_replace.prev')}
                title={`${t('find_replace.prev')} (Shift+Enter)`}
                disabled={matches.length === 0 || !!searchResult.error}
                onClick={() => navigateMatch(-1)}
              >
                <ChevronUp className="size-3.5" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                aria-label={t('find_replace.next')}
                title={`${t('find_replace.next')} (Enter)`}
                disabled={matches.length === 0 || !!searchResult.error}
                onClick={() => navigateMatch(1)}
              >
                <ChevronDown className="size-3.5" />
              </Button>
            </div>

            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t('find_replace.close')}
              title={`${t('find_replace.close')} (Esc)`}
              onClick={closeFind}
            >
              <X className="size-3.5" />
            </Button>
          </div>

          {replaceOpen && (
            <div className="find-replace-row pl-7">
              <Input
                ref={replaceInputRef}
                type="text"
                value={replacement}
                disabled={readOnly}
                aria-label={t('find_replace.replace_label')}
                placeholder={t('find_replace.replace_placeholder')}
                className="h-8 flex-1 min-w-[160px] text-xs bg-background"
                onChange={(e) => setReplacement(e.target.value)}
                onKeyDown={handleReplaceInputKeyDown}
              />
              <Button
                type="button"
                variant="outline"
                size="xs"
                disabled={readOnly || matches.length === 0 || !!searchResult.error}
                onClick={handleReplaceOne}
              >
                <Replace className="size-3" />
                {t('find_replace.replace_one')}
              </Button>
              <Button
                type="button"
                variant="secondary"
                size="xs"
                disabled={readOnly || matches.length === 0 || !!searchResult.error}
                onClick={handleReplaceAll}
              >
                <ReplaceAll className="size-3" />
                {t('find_replace.replace_all')}
              </Button>
            </div>
          )}

          {searchResult.error && (
            <p role="alert" className="text-xs text-destructive pl-7">
              {t('find_replace.invalid_regex', { message: searchResult.error })}
            </p>
          )}
        </div>
      )}

      {/* Always-mounted live region outside toolbar for replace / undo / redo feedback. */}
      <p role="status" aria-live="polite" className="sr-only">
        {statusMessage}
      </p>

      {!hasSegments ? (
        <div className="empty">
          <AudioLines className="size-8 text-muted-foreground" />
          <h3>Seu áudio, em palavras.</h3>
          <p>Os trechos aparecerão aqui conforme forem transcritos.</p>
        </div>
      ) : viewMode === 'continuous' ? (
        <div className="continuous-transcript">
          {segments.map((segment, index) => {
            const segHasMatches = shouldHighlight && matchesBySegment.has(index)
            return (
              <span key={index}>
                <span
                  className="continuous-segment"
                  title={`${formatTime(segment.start)} · ${t('find_replace.continuous_match_hint')}`}
                  onDoubleClick={() => {
                    if (readOnly) return
                    setViewMode('segments')
                    enterEditSegment(index)
                  }}
                >
                  {segHasMatches ? renderHighlightedText(index, segment.text) : segment.text}
                </span>
                {index < segments.length - 1 ? ' ' : ''}
              </span>
            )
          })}
        </div>
      ) : (
        <div className="segments">
          {segments.map((segment, index) => {
            const segHasMatches = shouldHighlight && matchesBySegment.has(index)
            const showHighlight = segHasMatches && editingSegment !== index
            return (
              <div className="segment" key={index}>
                <span>{formatTime(segment.start)}</span>
                {showHighlight ? (
                  <div
                    role={readOnly ? undefined : 'button'}
                    tabIndex={readOnly ? undefined : 0}
                    aria-label={readOnly ? undefined : `Trecho ${index + 1}`}
                    title={readOnly ? undefined : t('find_replace.edit_segment_hint')}
                    className={`segment-highlight ${readOnly ? 'segment-highlight-readonly' : ''}`}
                    onClick={() => enterEditSegment(index)}
                    onKeyDown={(e) => {
                      if (!readOnly && (e.key === 'Enter' || e.key === ' ')) {
                        e.preventDefault()
                        enterEditSegment(index)
                      }
                    }}
                  >
                    {renderHighlightedText(index, segment.text)}
                  </div>
                ) : (
                  <Textarea
                    ref={(el) => {
                      if (el) textareaRefs.current.set(index, el)
                      else textareaRefs.current.delete(index)
                    }}
                    aria-label={`Trecho ${index + 1}`}
                    readOnly={readOnly}
                    value={segment.text}
                    onBlur={() => {
                      setEditingSegment((curr) => (curr === index ? null : curr))
                    }}
                    onChange={(e) => onEdit(index, e.target.value)}
                  />
                )}
              </div>
            )
          })}
        </div>
      )}

      {hasSegments && (
        <small className="editor-note">
          Edições são salvas no histórico ao exportar.{' '}
          {segments.some((s) => s.timing === 'approximate')
            ? 'Tempos aproximados pelos blocos de áudio; revise antes de usar como legenda.'
            : 'Timestamps se referem ao áudio original.'}
        </small>
      )}
    </section>
  )
}
