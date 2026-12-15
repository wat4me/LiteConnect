import { expect, it } from 'vitest'
import { restoreEditorEndings } from './editorLineEndings'

it('retains mixed separators and a trailing newline', () => {
  expect(restoreEditorEndings('a\r\nb\nc\rd\r\n', 'a\nB\nc\nd\n')).toBe('a\r\nB\nc\rd\r\n')
  expect(restoreEditorEndings('a\r\nb\nc', 'a\nb\nadded\nc')).toBe('a\r\nb\nadded\nc')
  expect(restoreEditorEndings('a\r\nb', 'a\nb\nc')).toBe('a\r\nb\r\nc')
})
