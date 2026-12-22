import type { Segment } from '../shared/types.ts'

export interface SearchOptions {
  caseSensitive: boolean
  wholeWord: boolean
  regex: boolean
}

export interface SearchMatch {
  /** Zero-based index into the `segments` array. */
  segmentIndex: number
  /** Inclusive UTF-16 code unit start offset within `segment.text`. */
  start: number
  /** Exclusive UTF-16 code unit end offset within `segment.text`. */
  end: number
  /** Exact matched substring. */
  text: string
}

export interface SearchResult {
  matches: SearchMatch[]
  error: string | null
  truncated: boolean
}

export interface ReplaceResult {
  segments: Segment[]
  replacedCount: number
  nextActiveIndex: number
  error: string | null
}

export interface TextHighlightPart {
  text: string
  isMatch: boolean
  /** Index in the global `matches` array when `isMatch` is true, else -1. */
  matchIndex: number
}

export const DEFAULT_SEARCH_OPTIONS: SearchOptions = {
  caseSensitive: false,
  wholeWord: false,
  regex: false
}

export const MAX_SEARCH_MATCHES = 10_000

const WORD_CHAR_RE = /[\p{L}\p{N}_]/u

/** Escapes all regular expression metacharacters for literal matching. */
export function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
}

function getCharBefore(text: string, index: number): string {
  if (index <= 0) return ''
  const prev = text.charCodeAt(index - 1)
  if (prev >= 0xdc00 && prev <= 0xdfff && index >= 2) {
    return text.slice(index - 2, index)
  }
  return text.charAt(index - 1)
}

function getCharAt(text: string, index: number): string {
  if (index >= text.length) return ''
  const code = text.charCodeAt(index)
  if (code >= 0xd800 && code <= 0xdbff && index + 1 < text.length) {
    return text.slice(index, index + 2)
  }
  return text.charAt(index)
}

/**
 * Checks Unicode-aware word boundaries so accented Portuguese words
 * (e.g. `ação`, `não`, `café`) are matched properly as whole words.
 */
export function isUnicodeWordBoundary(text: string, start: number, end: number): boolean {
  const before = getCharBefore(text, start)
  const after = getCharAt(text, end)
  const beforeIsWord = before.length > 0 && WORD_CHAR_RE.test(before)
  const afterIsWord = after.length > 0 && WORD_CHAR_RE.test(after)
  return !beforeIsWord && !afterIsWord
}

/** Compiles a safe global search RegExp or returns a syntax error message without throwing. */
export function compileSearchRegex(
  query: string,
  options: SearchOptions
): { regex: RegExp | null; error: string | null } {
  if (!query) {
    return { regex: null, error: null }
  }
  const source = options.regex ? query : escapeRegExp(query)
  const flags = options.caseSensitive ? 'gu' : 'giu'
  try {
    return { regex: new RegExp(source, flags), error: null }
  } catch (err) {
    // Fallback without Unicode strictness for valid JS patterns containing lone escapes
    if (options.regex) {
      try {
        const fallbackFlags = options.caseSensitive ? 'g' : 'gi'
        return { regex: new RegExp(source, fallbackFlags), error: null }
      } catch (fallbackErr) {
        return {
          regex: null,
          error: fallbackErr instanceof Error ? fallbackErr.message : String(fallbackErr)
        }
      }
    }
    return {
      regex: null,
      error: err instanceof Error ? err.message : String(err)
    }
  }
}

function advanceIndex(text: string, index: number): number {
  const code = text.charCodeAt(index)
  if (code >= 0xd800 && code <= 0xdbff && index + 1 < text.length) {
    return index + 2
  }
  return index + 1
}

/** Finds all matches across segments safely, enforcing whole-word, zero-length, and max caps. */
export function findMatches(
  segments: ReadonlyArray<Pick<Segment, 'text'>>,
  query: string,
  options: SearchOptions = DEFAULT_SEARCH_OPTIONS,
  maxMatches: number = MAX_SEARCH_MATCHES
): SearchResult {
  const { regex, error } = compileSearchRegex(query, options)
  if (error) {
    return { matches: [], error, truncated: false }
  }
  if (!regex) {
    return { matches: [], error: null, truncated: false }
  }

  const matches: SearchMatch[] = []
  let truncated = false

  for (let segmentIndex = 0; segmentIndex < segments.length; segmentIndex++) {
    const text = segments[segmentIndex].text
    if (!text) continue
    regex.lastIndex = 0

    let match: RegExpExecArray | null
    while ((match = regex.exec(text)) !== null) {
      const matchedText = match[0]
      const start = match.index
      const end = start + matchedText.length

      if (matchedText.length === 0) {
        // Guard against infinite loops on zero-width regex matches like `^`, `$`, or `a*`.
        if (start >= text.length) break
        regex.lastIndex = advanceIndex(text, start)
        continue
      }

      if (options.wholeWord && !isUnicodeWordBoundary(text, start, end)) {
        // Step forward by one code point so nested valid matches aren't skipped.
        regex.lastIndex = advanceIndex(text, start)
        continue
      }

      matches.push({ segmentIndex, start, end, text: matchedText })
      if (matches.length >= maxMatches) {
        truncated = true
        break
      }
    }

    if (truncated) break
  }

  return { matches, error: null, truncated }
}

function expandRegexReplacement(execMatch: RegExpExecArray, replacement: string): string {
  const fullMatch = execMatch[0]
  const index = execMatch.index
  const input = execMatch.input ?? fullMatch
  return replacement.replace(/\$([&`'$]|\d{1,2})/g, (token, spec: string) => {
    if (spec === '$') return '$'
    if (spec === '&') return fullMatch
    if (spec === '`') return input.slice(0, index)
    if (spec === "'") return input.slice(index + fullMatch.length)
    const groupIdx = Number(spec)
    if (groupIdx >= 1 && groupIdx < execMatch.length) {
      return execMatch[groupIdx] ?? ''
    }
    return token
  })
}

function computeReplacement(
  fullText: string,
  match: SearchMatch,
  replacement: string,
  query: string,
  options: SearchOptions
): string {
  if (!options.regex) {
    // Literal replacement: never interpret `$1`, `$&`, etc.
    return replacement
  }
  const { regex, error } = compileSearchRegex(query, options)
  if (error || !regex) return replacement
  regex.lastIndex = match.start
  const execMatch = regex.exec(fullText)
  if (!execMatch || execMatch.index !== match.start || execMatch[0] !== match.text) {
    return replacement
  }
  return expandRegexReplacement(execMatch, replacement)
}

/** Replaces a single match and returns updated segments plus the next active match index. */
export function replaceOneMatch(
  segments: ReadonlyArray<Segment>,
  match: SearchMatch,
  replacement: string,
  query: string,
  options: SearchOptions = DEFAULT_SEARCH_OPTIONS
): ReplaceResult {
  const { error } = compileSearchRegex(query, options)
  if (error) {
    return {
      segments: segments as Segment[],
      replacedCount: 0,
      nextActiveIndex: 0,
      error
    }
  }

  const target = segments[match.segmentIndex]
  if (!target) {
    return {
      segments: segments as Segment[],
      replacedCount: 0,
      nextActiveIndex: 0,
      error: null
    }
  }

  const currentSlice = target.text.slice(match.start, match.end)
  if (currentSlice !== match.text) {
    return {
      segments: segments as Segment[],
      replacedCount: 0,
      nextActiveIndex: 0,
      error: null
    }
  }

  const replacementText = computeReplacement(target.text, match, replacement, query, options)
  const nextText =
    target.text.slice(0, match.start) + replacementText + target.text.slice(match.end)

  if (nextText === target.text) {
    const remaining = findMatches(segments, query, options)
    const idx = remaining.matches.findIndex(
      (m) =>
        m.segmentIndex > match.segmentIndex ||
        (m.segmentIndex === match.segmentIndex && m.start > match.start)
    )
    return {
      segments: segments as Segment[],
      replacedCount: 0,
      nextActiveIndex: idx >= 0 ? idx : 0,
      error: null
    }
  }

  const nextSegments = segments.map((segment, index) =>
    index === match.segmentIndex ? { ...segment, text: nextText } : segment
  )

  const afterCursor = match.start + replacementText.length
  const nextResult = findMatches(nextSegments, query, options)
  const nextIdx = nextResult.matches.findIndex(
    (m) =>
      m.segmentIndex > match.segmentIndex ||
      (m.segmentIndex === match.segmentIndex && m.start >= afterCursor)
  )

  return {
    segments: nextSegments,
    replacedCount: 1,
    nextActiveIndex: nextResult.matches.length === 0 ? 0 : nextIdx >= 0 ? nextIdx : 0,
    error: null
  }
}

/** Atomically replaces all matches across all segments in a single array update. */
export function replaceAllMatches(
  segments: ReadonlyArray<Segment>,
  query: string,
  replacement: string,
  options: SearchOptions = DEFAULT_SEARCH_OPTIONS
): { segments: Segment[]; replacedCount: number; error: string | null } {
  const { matches, error } = findMatches(segments, query, options, Number.MAX_SAFE_INTEGER)
  if (error) {
    return { segments: segments as Segment[], replacedCount: 0, error }
  }
  if (matches.length === 0) {
    return { segments: segments as Segment[], replacedCount: 0, error: null }
  }

  const matchesBySegment = new Map<number, SearchMatch[]>()
  for (const match of matches) {
    const list = matchesBySegment.get(match.segmentIndex)
    if (list) list.push(match)
    else matchesBySegment.set(match.segmentIndex, [match])
  }

  let replacedCount = 0
  let changed = false

  const nextSegments = segments.map((segment, index) => {
    const segMatches = matchesBySegment.get(index)
    if (!segMatches || segMatches.length === 0) return segment

    let out = ''
    let cursor = 0
    for (const match of segMatches) {
      if (match.start < cursor) continue
      out += segment.text.slice(cursor, match.start)
      const replacementText = computeReplacement(segment.text, match, replacement, query, options)
      out += replacementText
      cursor = match.end
      replacedCount += 1
    }
    out += segment.text.slice(cursor)

    if (out !== segment.text) {
      changed = true
      return { ...segment, text: out }
    }
    return segment
  })

  if (!changed) {
    return { segments: segments as Segment[], replacedCount: 0, error: null }
  }

  return { segments: nextSegments, replacedCount, error: null }
}

/** Splits a segment's text into plain and matched parts with global match indices for highlighting. */
export function splitTextByMatches(
  text: string,
  segmentMatches: ReadonlyArray<{ match: SearchMatch; globalIndex: number }>
): TextHighlightPart[] {
  if (segmentMatches.length === 0) {
    return [{ text, isMatch: false, matchIndex: -1 }]
  }

  const parts: TextHighlightPart[] = []
  let cursor = 0

  for (const { match, globalIndex } of segmentMatches) {
    if (match.start < cursor || match.start > text.length) continue
    if (match.start > cursor) {
      parts.push({ text: text.slice(cursor, match.start), isMatch: false, matchIndex: -1 })
    }
    const end = Math.min(match.end, text.length)
    parts.push({ text: text.slice(match.start, end), isMatch: true, matchIndex: globalIndex })
    cursor = end
  }

  if (cursor < text.length) {
    parts.push({ text: text.slice(cursor), isMatch: false, matchIndex: -1 })
  }

  return parts
}

/** Wraps a match index safely within `[0, total - 1]`. */
export function wrapMatchIndex(index: number, total: number): number {
  if (total <= 0) return 0
  return ((index % total) + total) % total
}
