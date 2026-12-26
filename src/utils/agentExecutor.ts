import {invoke} from '@tauri-apps/api/core'
import {uploadFile} from '@loncra/antdv-pro'
import type {UploadFile} from 'antdv-next'
import {SOCKET_EVENT_TYPE} from '@/constants'
import {isTauri} from '@/utils/common'
import {resolveAgentWorkspaceRoot} from '@/utils/agentWorkspace'
import {useSocketStore} from '@/stores/socketStore'

type SocketStore = ReturnType<typeof useSocketStore>

const ACK_INLINE_LIMIT_BYTES = 32 * 1024

let registered = false

export function registerAgentFilesystemExecutor(socketStore: SocketStore): void {
  if (!isTauri() || registered) {
    return
  }
  registered = true

  socketStore.ackSubscribe(SOCKET_EVENT_TYPE.AGENT_FILESYSTEM_REQUEST, async (payload, ack) => {
    try {
      const body = typeof payload === 'string' ? JSON.parse(payload) : payload
      const requestId = body?.data?.requestId || `${Date.now()}`
      const operation = body?.data?.operation
      const params = body?.data?.params ?? {}
      const scope = body?.data?.scope
      let result;
      if (scope?.type === 'store') {
        result = await invoke('agent_fs', {operation, params, scope: 'store', base: scope.base ?? '', root: ''})
      } else {
        const root = await resolveAgentWorkspaceRoot(scope)
        result = await invoke('agent_fs', {operation, params, scope: 'workspace', root})
      }
      ack(await toAckPayload(result, requestId))
    } catch (error) {
      ack({
        mode: 'inline',
        data: {
          status: 500,
          executeCode: '500',
          message: error instanceof Error ? error.message : String(error),
          data: null,
        },
      })
    }
  })
}

async function toAckPayload(result: unknown, requestId: string): Promise<{mode: 'inline' | 'object', data: unknown}> {
  const text = JSON.stringify(result)
  if (new TextEncoder().encode(text).length <= ACK_INLINE_LIMIT_BYTES) {
    return {mode: 'inline', data: result}
  }
  const file = new File([text], `${requestId}.json`, {type: 'application/json'})
  const uploadItem = {
    uid: requestId,
    name: file.name,
    size: file.size,
    type: file.type,
    originFileObj: file,
  } as UploadFile
  const written = await uploadFile(uploadItem, 'temp', {
    postFilename: 'file',
    promiseLimit: 3,
    param: {prefix: 'agent-rpc/'},
  })
  return {mode: 'object', data: written}
}
