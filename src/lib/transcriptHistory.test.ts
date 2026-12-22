import { describe, it } from 'node:test'
import assert from 'node:assert/strict'
import type { Segment } from '../shared/types.ts'
import {
  canRedo,
  canUndo,
  createHistoryState,
  recordEdit,
  redoEdit,
  undoEdit
} from './transcriptHistory.ts'
import { replaceAllMatches, DEFAULT_SEARCH_OPTIONS } from './transcriptSearch.ts'

function seg(text: string, start = 0, end = 5): Segment {
  return { text, start, end }
}

describe('transcriptHistory', () => {
  it('starts empty with undo and redo disabled', () => {
    const state = createHistoryState()
    assert.equal(canUndo(state), false)
    assert.equal(canRedo(state), false)
    assert.equal(undoEdit(state, [seg('a')]), null)
    assert.equal(redoEdit(state, [seg('a')]), null)
  })

  it('ignores no-op edits without polluting history or clearing redo', () => {
    const s0 = [seg('hello')]
    const s1 = [seg('world')]
    let state = recordEdit(createHistoryState(), s0, s1, { kind: 'atomic', now: 100 })
    const undone = undoEdit(state, s1)
    assert.ok(undone)
    state = undone.state
    assert.equal(canRedo(state), true)

    const sameState = recordEdit(state, s0, [seg('hello')], { kind: 'atomic', now: 200 })
    assert.equal(sameState, state)
    assert.equal(canRedo(sameState), true)
  })

  it('coalesces rapid typing within the same segment and splits on pause or segment change', () => {
    const s0 = [seg('a'), seg('other')]
    const s1 = [seg('ab'), seg('other')]
    const s2 = [seg('abc'), seg('other')]
    const s3 = [seg('abcd'), seg('other')]
    const s4 = [seg('abcd'), seg('other!')]

    let state = createHistoryState()
    state = recordEdit(state, s0, s1, { kind: 'typing', segmentIndex: 0, now: 1000 })
    state = recordEdit(state, s1, s2, { kind: 'typing', segmentIndex: 0, now: 1300 })
    assert.equal(state.past.length, 1)

    // After coalescing window (>700ms) it records a new undo entry
    state = recordEdit(state, s2, s3, { kind: 'typing', segmentIndex: 0, now: 2500 })
    assert.equal(state.past.length, 2)

    // Switching segment always creates a new undo entry
    state = recordEdit(state, s3, s4, { kind: 'typing', segmentIndex: 1, now: 2600 })
    assert.equal(state.past.length, 3)

    const u1 = undoEdit(state, s4)
    assert.deepEqual(u1?.segments, s3)
    const u2 = undoEdit(u1!.state, u1!.segments)
    assert.deepEqual(u2?.segments, s2)
    const u3 = undoEdit(u2!.state, u2!.segments)
    assert.deepEqual(u3?.segments, s0)
  })

  it('undoes an entire Replace All operation in a single atomic undo step and redoes cleanly', () => {
    const original = [seg('erro um'), seg('outro erro aqui'), seg('sem erro?')]
    const replaced = replaceAllMatches(original, 'erro', 'acerto', DEFAULT_SEARCH_OPTIONS)
    assert.equal(replaced.replacedCount, 3)

    const stateAfterReplace = recordEdit(createHistoryState(), original, replaced.segments, {
      kind: 'atomic',
      now: 1000
    })
    assert.equal(stateAfterReplace.past.length, 1)
    assert.equal(canUndo(stateAfterReplace), true)
    assert.equal(canRedo(stateAfterReplace), false)

    const undone = undoEdit(stateAfterReplace, replaced.segments)
    assert.ok(undone)
    assert.deepEqual(undone.segments, original)
    assert.equal(canUndo(undone.state), false)
    assert.equal(canRedo(undone.state), true)

    const redone = redoEdit(undone.state, undone.segments)
    assert.ok(redone)
    assert.deepEqual(redone.segments, replaced.segments)
    assert.equal(canUndo(redone.state), true)
    assert.equal(canRedo(redone.state), false)
  })

  it('enforces maxHistory bound and clears redo branch on new edits', () => {
    let state = createHistoryState()
    let curr = [seg('v0')]
    for (let i = 1; i <= 5; i++) {
      const next = [seg(`v${i}`)]
      state = recordEdit(state, curr, next, { kind: 'atomic', now: i * 1000, maxHistory: 3 })
      curr = next
    }
    assert.equal(state.past.length, 3)
    assert.deepEqual(state.past[0], [seg('v2')])

    const undone = undoEdit(state, curr, 3)
    assert.ok(undone)
    assert.equal(canRedo(undone.state), true)

    const branched = recordEdit(undone.state, undone.segments, [seg('branch')], {
      kind: 'atomic',
      now: 9000,
      maxHistory: 3
    })
    assert.equal(canRedo(branched), false)
  })

  it('deep-clones segments so external mutations do not corrupt stored snapshots', () => {
    const initial = [seg('original')]
    const edited = [seg('edited')]
    const state = recordEdit(createHistoryState(), initial, edited, { kind: 'atomic' })
    initial[0].text = 'mutated!'
    const undone = undoEdit(state, edited)
    assert.equal(undone?.segments[0].text, 'original')
  })
})
