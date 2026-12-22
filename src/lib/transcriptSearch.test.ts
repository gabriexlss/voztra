import { describe, it } from 'node:test'
import assert from 'node:assert/strict'
import type { Segment } from '../shared/types.ts'
import {
  DEFAULT_SEARCH_OPTIONS,
  compileSearchRegex,
  escapeRegExp,
  findMatches,
  replaceAllMatches,
  replaceOneMatch,
  splitTextByMatches,
  wrapMatchIndex
} from './transcriptSearch.ts'

function seg(text: string, start = 0, end = 5): Segment {
  return { text, start, end }
}

describe('transcriptSearch', () => {
  it('escapes regex metacharacters for literal searches', () => {
    assert.equal(escapeRegExp('R$ 100.00 (ok)? [a+b]*'), 'R\\$ 100\\.00 \\(ok\\)\\? \\[a\\+b\\]\\*')
  })

  it('finds case-insensitive literal matches across multiple segments', () => {
    const segments = [seg('Olá Voztra, bem-vindo ao voztra.'), seg('VOZTRA desktop')]
    const result = findMatches(segments, 'voztra', DEFAULT_SEARCH_OPTIONS)
    assert.equal(result.error, null)
    assert.equal(result.truncated, false)
    assert.equal(result.matches.length, 3)
    assert.deepEqual(result.matches[0], { segmentIndex: 0, start: 4, end: 10, text: 'Voztra' })
    assert.deepEqual(result.matches[1], { segmentIndex: 0, start: 25, end: 31, text: 'voztra' })
    assert.deepEqual(result.matches[2], { segmentIndex: 1, start: 0, end: 6, text: 'VOZTRA' })
  })

  it('respects caseSensitive option', () => {
    const segments = [seg('Olá Voztra e voztra e VOZTRA')]
    const result = findMatches(segments, 'Voztra', {
      caseSensitive: true,
      wholeWord: false,
      regex: false
    })
    assert.equal(result.matches.length, 1)
    assert.equal(result.matches[0].text, 'Voztra')
  })

  it('respects Unicode-aware wholeWord for accented Portuguese text', () => {
    const segments = [seg('ação reação nação ação! não anão não.')]
    const acaoResult = findMatches(segments, 'ação', {
      caseSensitive: false,
      wholeWord: true,
      regex: false
    })
    assert.equal(acaoResult.matches.length, 2)
    assert.equal(acaoResult.matches[0].start, 0)
    assert.equal(acaoResult.matches[1].start, 18)

    const naoResult = findMatches(segments, 'não', {
      caseSensitive: false,
      wholeWord: true,
      regex: false
    })
    assert.equal(naoResult.matches.length, 2)
    assert.equal(naoResult.matches[0].start, 24)
    assert.equal(naoResult.matches[1].start, 33)
  })

  it('handles regex mode, invalid regex safely, and zero-length match guards', () => {
    const segments = [seg('item 12, item 345, fim')]
    const valid = findMatches(segments, '\\d+', {
      caseSensitive: false,
      wholeWord: false,
      regex: true
    })
    assert.equal(valid.error, null)
    assert.deepEqual(
      valid.matches.map((m) => m.text),
      ['12', '345']
    )

    const invalid = findMatches(segments, '[unclosed(', {
      caseSensitive: false,
      wholeWord: false,
      regex: true
    })
    assert.equal(invalid.matches.length, 0)
    assert.ok(invalid.error && invalid.error.length > 0)

    const zeroWidth = findMatches(segments, 'a*', {
      caseSensitive: false,
      wholeWord: false,
      regex: true
    })
    assert.equal(zeroWidth.error, null)
    assert.equal(zeroWidth.matches.length, 0)

    const compiledEmpty = compileSearchRegex('', DEFAULT_SEARCH_OPTIONS)
    assert.equal(compiledEmpty.regex, null)
    assert.equal(compiledEmpty.error, null)
  })

  it('truncates cleanly when exceeding maxMatches cap', () => {
    const segments = [seg('a '.repeat(20))]
    const result = findMatches(segments, 'a', DEFAULT_SEARCH_OPTIONS, 5)
    assert.equal(result.truncated, true)
    assert.equal(result.matches.length, 5)
  })

  it('replaces a single match literally without interpreting $ sequences', () => {
    const segments = [seg('preço foo e outro foo', 10, 20)]
    const found = findMatches(segments, 'foo', DEFAULT_SEARCH_OPTIONS)
    const replaced = replaceOneMatch(
      segments,
      found.matches[0],
      '$100',
      'foo',
      DEFAULT_SEARCH_OPTIONS
    )
    assert.equal(replaced.error, null)
    assert.equal(replaced.replacedCount, 1)
    assert.equal(replaced.segments[0].text, 'preço $100 e outro foo')
    assert.equal(replaced.segments[0].start, 10)
    assert.equal(replaced.segments[0].end, 20)
    assert.equal(replaced.nextActiveIndex, 0)
  })

  it('replaces a single match with regex capture groups and lookbehind', () => {
    const segments = [seg('2026-12-22 e 2025-01-02')]
    const opts = { caseSensitive: false, wholeWord: false, regex: true }
    const found = findMatches(segments, '(\\d{4})-(\\d{2})-(\\d{2})', opts)
    const replaced = replaceOneMatch(
      segments,
      found.matches[0],
      '$3/$2/$1',
      '(\\d{4})-(\\d{2})-(\\d{2})',
      opts
    )
    assert.equal(replaced.replacedCount, 1)
    assert.equal(replaced.segments[0].text, '22/12/2026 e 2025-01-02')

    const lbSeg = [seg('R$ 50 e R$ 80')]
    const lbReplaced = replaceAllMatches(lbSeg, '(?<=R\\$ )\\d+', '[$&]', opts)
    assert.equal(lbReplaced.replacedCount, 2)
    assert.equal(lbReplaced.segments[0].text, 'R$ [50] e R$ [80]')
  })

  it('replaces all matches atomically and leaves segments unchanged when no match', () => {
    const segments = [seg('foo bar foo', 0, 5), seg('sem alvo', 5, 9), seg('FOO!', 9, 12)]
    const noHit = replaceAllMatches(segments, 'xyz', 'abc', DEFAULT_SEARCH_OPTIONS)
    assert.equal(noHit.replacedCount, 0)
    assert.equal(noHit.segments, segments)

    const result = replaceAllMatches(segments, 'foo', 'baz', DEFAULT_SEARCH_OPTIONS)
    assert.equal(result.error, null)
    assert.equal(result.replacedCount, 3)
    assert.equal(result.segments[0].text, 'baz bar baz')
    assert.equal(result.segments[1].text, 'sem alvo')
    assert.equal(result.segments[2].text, 'baz!')
  })

  it('splits text accurately for highlight rendering and wraps indices', () => {
    const segments = [seg('um dois um')]
    const found = findMatches(segments, 'um', DEFAULT_SEARCH_OPTIONS)
    const parts = splitTextByMatches(
      segments[0].text,
      found.matches.map((match, globalIndex) => ({ match, globalIndex }))
    )
    assert.deepEqual(parts, [
      { text: 'um', isMatch: true, matchIndex: 0 },
      { text: ' dois ', isMatch: false, matchIndex: -1 },
      { text: 'um', isMatch: true, matchIndex: 1 }
    ])
    assert.equal(wrapMatchIndex(-1, 3), 2)
    assert.equal(wrapMatchIndex(3, 3), 0)
    assert.equal(wrapMatchIndex(0, 0), 0)
  })
})
