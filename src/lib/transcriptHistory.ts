import type { Segment } from '../shared/types.ts'

export type EditKind = 'typing' | 'atomic'

export interface LastEditMeta {
  kind: EditKind
  segmentIndex?: number
  timestamp: number
}

export interface TranscriptHistoryState {
  past: Segment[][]
  future: Segment[][]
  lastEdit?: LastEditMeta
}

export interface RecordEditOptions {
  kind?: EditKind
  segmentIndex?: number
  now?: number
  maxHistory?: number
  coalesceMs?: number
}

export const DEFAULT_MAX_HISTORY = 100
export const DEFAULT_COALESCE_MS = 700

/** Creates an empty Undo/Redo history stack for a transcript job. */
export function createHistoryState(): TranscriptHistoryState {
  return { past: [], future: [] }
}

/** Shallow-clones segment entries so future mutations never corrupt stored snapshots. */
export function cloneSegments(segments: ReadonlyArray<Segment>): Segment[] {
  return segments.map((segment) => ({ ...segment }))
}

/** Returns true when two segment arrays have identical length and text/timestamps. */
export function segmentsEqual(
  a: ReadonlyArray<Segment>,
  b: ReadonlyArray<Segment>
): boolean {
  if (a === b) return true
  if (a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    if (
      a[i].text !== b[i].text ||
      a[i].start !== b[i].start ||
      a[i].end !== b[i].end
    ) {
      return false
    }
  }
  return true
}

/**
 * Records a transcript edit onto the undo stack and clears redo history.
 * Rapid typing within the same segment coalesces into one undo step,
 * whereas `atomic` edits (Replace / Replace all) always create a distinct step.
 */
export function recordEdit(
  state: TranscriptHistoryState,
  previousSegments: ReadonlyArray<Segment>,
  nextSegments: ReadonlyArray<Segment>,
  options: RecordEditOptions = {}
): TranscriptHistoryState {
  if (segmentsEqual(previousSegments, nextSegments)) {
    return state
  }

  const kind = options.kind ?? 'atomic'
  const now = options.now ?? Date.now()
  const maxHistory = Math.max(1, options.maxHistory ?? DEFAULT_MAX_HISTORY)
  const coalesceMs = options.coalesceMs ?? DEFAULT_COALESCE_MS

  const canCoalesce =
    kind === 'typing' &&
    state.lastEdit?.kind === 'typing' &&
    state.lastEdit.segmentIndex !== undefined &&
    state.lastEdit.segmentIndex === options.segmentIndex &&
    state.past.length > 0 &&
    now - state.lastEdit.timestamp >= 0 &&
    now - state.lastEdit.timestamp <= coalesceMs

  if (canCoalesce) {
    return {
      past: state.past,
      future: [],
      lastEdit: {
        kind: 'typing',
        segmentIndex: options.segmentIndex,
        timestamp: now
      }
    }
  }

  const nextPast = [...state.past, cloneSegments(previousSegments)]
  if (nextPast.length > maxHistory) {
    nextPast.splice(0, nextPast.length - maxHistory)
  }

  return {
    past: nextPast,
    future: [],
    lastEdit: {
      kind,
      segmentIndex: options.segmentIndex,
      timestamp: now
    }
  }
}

/** Pops the most recent snapshot from `past` and pushes `currentSegments` to `future`. */
export function undoEdit(
  state: TranscriptHistoryState,
  currentSegments: ReadonlyArray<Segment>,
  maxHistory: number = DEFAULT_MAX_HISTORY
): { state: TranscriptHistoryState; segments: Segment[] } | null {
  if (state.past.length === 0) return null

  const previous = state.past[state.past.length - 1]
  const nextPast = state.past.slice(0, -1)
  const nextFuture = [...state.future, cloneSegments(currentSegments)]
  const cap = Math.max(1, maxHistory)
  if (nextFuture.length > cap) {
    nextFuture.splice(0, nextFuture.length - cap)
  }

  return {
    state: {
      past: nextPast,
      future: nextFuture,
      lastEdit: undefined
    },
    segments: cloneSegments(previous)
  }
}

/** Pops the next snapshot from `future` and pushes `currentSegments` back to `past`. */
export function redoEdit(
  state: TranscriptHistoryState,
  currentSegments: ReadonlyArray<Segment>,
  maxHistory: number = DEFAULT_MAX_HISTORY
): { state: TranscriptHistoryState; segments: Segment[] } | null {
  if (state.future.length === 0) return null

  const next = state.future[state.future.length - 1]
  const nextFuture = state.future.slice(0, -1)
  const nextPast = [...state.past, cloneSegments(currentSegments)]
  const cap = Math.max(1, maxHistory)
  if (nextPast.length > cap) {
    nextPast.splice(0, nextPast.length - cap)
  }

  return {
    state: {
      past: nextPast,
      future: nextFuture,
      lastEdit: undefined
    },
    segments: cloneSegments(next)
  }
}

export function canUndo(state?: TranscriptHistoryState): boolean {
  return !!state && state.past.length > 0
}

export function canRedo(state?: TranscriptHistoryState): boolean {
  return !!state && state.future.length > 0
}
