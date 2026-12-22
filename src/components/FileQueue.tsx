import { useEffect, useState, type JSX } from 'react'
import { FileAudio, FileVideo, Upload, X } from 'lucide-react'
import type { AudioFile } from '@/shared/types'
import { useI18n } from '../lib/i18n'
import { Button } from './ui/button'

const VIDEO_EXTENSION_SET = new Set(['mp4', 'mkv', 'mov', 'webm', 'm4v', 'avi'])

function isVideoFileName(name: string): boolean {
  const dot = name.lastIndexOf('.')
  if (dot < 0 || dot === name.length - 1) return false
  return VIDEO_EXTENSION_SET.has(name.slice(dot + 1).toLowerCase())
}

/** Accepts audio and video files via native dialog or Tauri OS drag-and-drop (`onDragDropEvent`). */
export function FileQueue({
  files,
  onAdd,
  onRemove
}: {
  files: AudioFile[]
  onAdd: (paths?: string[]) => Promise<void>
  onRemove: (id: string) => void
}): JSX.Element {
  const { t } = useI18n()
  const [dragging, setDragging] = useState(false)

  useEffect(() => {
    return window.api.onDragDrop((event) => {
      if (event.type === 'enter' || event.type === 'over') {
        setDragging(true)
      } else if (event.type === 'leave') {
        setDragging(false)
      } else if (event.type === 'drop') {
        setDragging(false)
        if (event.paths && event.paths.length > 0) {
          void onAdd(event.paths)
        }
      }
    })
  }, [onAdd])

  return (
    <div>
      <button
        type="button"
        className={`dropzone ${dragging ? 'border-primary bg-accent' : ''}`}
        onClick={() => void onAdd()}
        onDragOver={(e) => {
          e.preventDefault()
          setDragging(true)
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={(e) => {
          e.preventDefault()
          setDragging(false)
          const paths = Array.from(e.dataTransfer.files)
            .map((f) => window.api.filePath(f))
            .filter(Boolean)
          if (paths.length > 0) void onAdd(paths)
        }}
      >
        <span className="rounded-xl border bg-card p-3">
          <Upload className="size-6 text-primary" />
        </span>
        <span className="font-medium mt-3">{t('transcription.dropzone_title')}</span>
        <span className="help mt-1">{t('transcription.dropzone_hint')}</span>
        <span className="text-[11px] text-muted-foreground mt-3">
          {t('transcription.dropzone_formats')}
        </span>
      </button>
      {!!files.length && (
        <div className="mt-4 max-h-56 overflow-auto divide-y">
          {files.map((file, index) => {
            const Icon = isVideoFileName(file.name) ? FileVideo : FileAudio
            return (
              <div key={file.id} className="flex items-center gap-3 py-2">
                <Icon className="size-4 text-muted-foreground shrink-0" />
                <span className="text-xs text-muted-foreground">
                  {String(index + 1).padStart(2, '0')}
                </span>
                <span className="text-sm truncate flex-1" title={file.path}>
                  {file.name}
                </span>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={t('transcription.remove_file', { name: file.name })}
                  onClick={() => onRemove(file.id)}
                >
                  <X />
                </Button>
              </div>
            )
          })}
        </div>
      )}
    </div>
  )
}
