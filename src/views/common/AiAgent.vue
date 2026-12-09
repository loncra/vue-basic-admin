<script setup lang="ts">
import {type ComponentInternalInstance, getCurrentInstance, onMounted} from 'vue'
import {AgentChat} from '@loncra/antdv-chat-pro'
import {buildAuthHeaders} from '@/requests'
import {agentConversationHost} from '@/utils/agentWorkspace'
import {requireNonNullOrUndefined} from '@/utils'
import {usePrincipalStore} from '@/stores/principalStore.ts'

defineOptions({
  name: 'CommonAiAgent',
})

const globalProperties =
  requireNonNullOrUndefined<ComponentInternalInstance>(getCurrentInstance()).appContext.config
    .globalProperties

const principalStore = usePrincipalStore()

const timeText = (unix?: number) => globalProperties.$dayjs(unix).fromNow()

const conversationHost = {
  ...agentConversationHost,
  onWorkspaceRemoved: () => {
    void principalStore.loadPluginInstalls()
  },
}

onMounted(() => {
  void principalStore.loadPluginInstalls()
})
</script>

<template>
  <div class="h-full min-h-120">
    <agent-chat
      :installs="principalStore.pluginInstalls"
      :self="{
        ...principalStore.state.details.metadata,
        systemName: principalStore.state.name,
        type: principalStore.state.type,
        grantedAuthorities: principalStore.state.grantedAuthorities,
      }"
      :build-headers="buildAuthHeaders"
      :time-text="timeText"
      :conversation-host="conversationHost"
      @pluginInstalled="() => principalStore.loadPluginInstalls()"
      @pluginUninstalled="() => principalStore.loadPluginInstalls()"
    >
      <template #agentAvatar>
        <icon-font type="icon-xiaojiage-a" />
      </template>
    </agent-chat>
  </div>
</template>
