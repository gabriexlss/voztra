import { useCallback, useEffect, useRef, useState } from 'react'
import { toast } from 'sonner'
import type { MicrophoneDevice } from '@/shared/types'

/**
 * Native Rust `cpal` microphone capture controller.
 * Lives at App level so navigating between pages never drops an active recording.
 */
export function useMicrophone(): {
  devices: MicrophoneDevice[]
  recording: boolean
  starting: boolean
  refreshDevices: () => Promise<void>
  start: (deviceId?: string) => Promise<void>
  finish: () => Promise<void>
} {
  const [devices, setDevices] = useState<MicrophoneDevice[]>([])
  const [recording, setRecording] = useState(false)
  const [starting, setStarting] = useState(false)
  const activeJobId = useRef<string | undefined>(undefined)

  const refreshDevices = useCallback(async () => {
    try {
      const list = await window.api.listMicrophones()
      setDevices(list ?? [])
    } catch {
      /* Ignore during initial boot or when no audio host is available. */
    }
  }, [])

  useEffect(() => {
    const unsubscribe = window.api.onEvent((e) => {
      if (
        ['complete', 'error', 'cancelled', 'fatal'].includes(e.type) &&
        activeJobId.current &&
        (!e.jobId || e.jobId === activeJobId.current)
      ) {
        activeJobId.current = undefined
        setRecording(false)
      }
    })
    return unsubscribe
  }, [])

  async function start(deviceId?: string): Promise<void> {
    if (activeJobId.current || starting) return
    setStarting(true)
    try {
      const jobId = await window.api.startMicrophone(deviceId || null)
      activeJobId.current = jobId
      setRecording(true)
    } catch (error) {
      toast.error(String(error))
    } finally {
      setStarting(false)
    }
  }

  async function finish(): Promise<void> {
    const jobId = activeJobId.current
    if (!jobId) return
    try {
      await window.api.finishMicrophone(jobId)
    } catch (error) {
      toast.error(String(error))
    } finally {
      activeJobId.current = undefined
      setRecording(false)
    }
  }

  return { devices, recording, starting, refreshDevices, start, finish }
}
