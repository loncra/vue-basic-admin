<script setup lang="ts">
import {iconFontRender} from '@/icons/iconFont'

import {type RouteLocationNormalized, type RouteLocationNormalizedLoaded} from 'vue-router'
import {
  type ComponentInternalInstance,
  getCurrentInstance,
  nextTick,
  onMounted,
  onUnmounted,
  provide,
  ref,
  watch
} from 'vue'
import type {MenuItemType} from 'antdv-next'
import {requireNonNullOrUndefined} from '@/utils'
import {
  APP_RELOAD_PROVIDE_KEY,
  LAYOUT_CONTENT_CLOSE_TAB_PROVIDE_KEY,
  LAYOUT_PANE_TITLE_PROVIDE_KEY
} from '@/constants'
import {useMenuPrincipalStore} from "@/stores/menuStore.ts";
import type {RouteResourceMetadata} from '@/stores/menuStore'
import i18n from "@/i18n";
import {getRouteTitle} from '@/routers'
import {useMessageServerStore} from "@/stores/messageServerStore.ts";
import LLayoutFooter from "@/components/layout/LayoutFooter.vue";

defineOptions({
  name: 'LLayoutContent',
})

const globalProperties =
  requireNonNullOrUndefined<ComponentInternalInstance>(getCurrentInstance()).appContext.config
    .globalProperties

const menuPrincipalStore = useMenuPrincipalStore()
const messageServerStore = useMessageServerStore()

const activeKey = ref<string>('')
const isRouterAlive = ref(true)
const isFullscreen = ref(false)
const isFullscreenExiting = ref(false)
const routeCacheVersions = ref<Record<string, number>>({})
const panes = ref<RouteResourceMetadata[]>([])

const pinnedRouteNames = ref<RouteResourceMetadata[]>([])
const fixedRouteNames = ref<Set<string>>(new Set())

const operateItems = ref<MenuItemType[]>([
  {
    key: 'close-others',
    label: globalProperties.$t('layoutContent.close.others'),
    icon: () => iconFontRender('loncra-copy-x'),
  },
  {
    key: 'close-right',
    label: globalProperties.$t('layoutContent.close.right'),
    icon: () => iconFontRender('loncra-list-x'),
  },
])

const HIDDEN_OPERATE_KEYS: string[] = ['unpin', 'pin']

provide(APP_RELOAD_PROVIDE_KEY, reload)
provide(LAYOUT_CONTENT_CLOSE_TAB_PROVIDE_KEY, removePaneByPage)
provide(LAYOUT_PANE_TITLE_PROVIDE_KEY, setPaneName)

function isRoutePageLoading(itemKey: string | number): boolean {
  const p = menuPrincipalStore.state.routeEnterPage
  return Boolean(p?.loading && String(itemKey) === p.fullPath)
}

function setPaneName(fullPath: string, name: string) {
  const pane = panes.value.find((p) => p.path === fullPath)
  if (!pane) {
    return
  }
  pane.name = name
}

function getFixedRoutesFromRouter(): RouteResourceMetadata[] {
  const homeRoute = globalProperties.$router.getRoutes().find((r) => r.name === import.meta.env.VITE_APP_HOME_PAGE_NAME)
  if (!homeRoute?.children?.length) {
    return []
  }
  const fixed = homeRoute.children
    .filter((r) => r.name && (r.meta?.fixed as boolean))
    .sort((a, b) => ((a.meta?.sort as number) ?? 0) - ((b.meta?.sort as number) ?? 0))
  return fixed
    .map((r) => globalProperties.$router.resolve({name: r.name as string}))
    .filter((loc) => loc.name)
    .map((loc) => menuPrincipalStore.toResourceRouteMetadata(loc as RouteLocationNormalizedLoaded))
}

function loadPinnedFromStorage(): RouteResourceMetadata[] {
  try {
    const raw = localStorage.getItem(import.meta.env.VITE_APP_LOCAL_STORAGE_FIXED_TABS_NAME)
    return raw ? (JSON.parse(raw) as RouteResourceMetadata[]) : []
  } catch {
    return []
  }
}

function getActiveRoute(route: RouteResourceMetadata) {
  let temp = route;
  if (route.parentKeepAlive) {
    const parent = globalProperties.$router
      .getRoutes()
      .find(r => [r.path, r.name].includes(String(route.parentKeepAlive)))
    if (parent) {
      const newRoute:RouteLocationNormalized = {
        ...parent,
        fullPath: route.path,
        matched: [],
        query: {},
        hash: "",
        redirectedFrom: undefined,
        params: {}
      }
      temp = menuPrincipalStore.toResourceRouteMetadata(newRoute)
    }
  }

  return temp;
}

function activateTab(route: RouteResourceMetadata) {
  const temp = getActiveRoute(route)

  panes.value = panes.value.filter(p => !p.deactivatedClose)
  let current = panes.value.find(p => p.path === temp.path)
  if (!current && route.parentKeepAlive) {
    current = panes.value.find(p => p.page === route.parentKeepAlive)
  }

  if (!current) {
    panes.value.push(temp);
  } else {
    if (route.parentKeepAlive) {
      current.path = String(route.path)
    } else if (globalProperties.$route.fullPath !== current.path) {
      globalProperties.$router.push(current.path)
    }
  }
  activeKey.value = temp.path as string
  if (temp.single) {
    const keepPath = temp.path
    const pageKey = temp.page
    const toRemove = panes.value.filter(
      (p) => p.page === pageKey && p.path !== keepPath && !isPaneFixed(p),
    )
    toRemove.forEach(incrementRouteCacheVersions)
    panes.value = panes.value.filter(
      (p) => !(p.page === pageKey && p.path !== keepPath) || isPaneFixed(p),
    )
  }
}

function getRouteCacheKey(route: RouteLocationNormalizedLoaded): string {
  const key = getRouteCachePrefix(route);
  const version = getRouteCacheValue(route)
  return String(`${key}-v${version}`)
}

function getRouteCachePrefix(route: RouteLocationNormalizedLoaded | RouteResourceMetadata) {
  if ((route as RouteLocationNormalizedLoaded).meta) {
    const loaded = (route as RouteLocationNormalizedLoaded)
    return String(loaded?.meta?.parentKeepAlive || loaded.fullPath);
  } else {
    const loaded = (route as RouteResourceMetadata)
    return String(loaded.parentKeepAlive || (loaded.path || loaded.page));
  }
}

function getRouteCacheValue(route: RouteLocationNormalizedLoaded | RouteResourceMetadata) {
  const key = getRouteCachePrefix(route);
  return routeCacheVersions.value[key] || 0
}

function incrementRouteCacheVersions(route:RouteLocationNormalizedLoaded | RouteResourceMetadata) {
  const key = getRouteCachePrefix(route)
  const v = getRouteCacheValue(route)
  routeCacheVersions.value[key] = v + 1
}

function changeTab(value: string | number) {
  const current = panes.value.find(p => p.path === value)
  if (!current) {
    return
  }
  activateTab(current)

  panes.value = panes.value.filter(p => !p.deactivatedClose)
}

function mounted(): void {
  const route = globalProperties.$route
  const fixedRoutes = getFixedRoutesFromRouter()
  pinnedRouteNames.value = loadPinnedFromStorage()
  const initialPanes: RouteResourceMetadata[] = []
  for (const r of fixedRoutes) {
    const name = r.path as string
    if (fixedRouteNames.value.has(name)) {
      continue;
    }
    fixedRouteNames.value.add(name)
  }

  for (const r of [...fixedRoutes, ...pinnedRouteNames.value]) {
    initialPanes.push(r)
  }

  initialPanes.map(r => panes.value.push(r))
  activateTab(menuPrincipalStore.toResourceRouteMetadata(route))
  if (!(route.fullPath in routeCacheVersions.value)) {
    routeCacheVersions.value[route.fullPath] = 0
  }
}

function removePaneByPage(page: string, activatePane:boolean = true): void {
  const pane = panes.value.find((p) => p.path === page)
  if (!pane) {
    return
  }
  const index = panes.value.findIndex((p) => p.path === page)
  const targetRoute = panes.value[index]
  if (targetRoute) {
    incrementRouteCacheVersions(targetRoute)
  }
  panes.value = panes.value.filter((p) => p.path !== page)
  if (!activatePane) {
    return
  }
  const change = panes.value[index - 1]
  if (change) {
    activateTab(change)
  }
}

function reload() {
  isRouterAlive.value = false
  nextTick(() => (isRouterAlive.value = true))
}

function exitFullscreen() {
  if (!isFullscreen.value || isFullscreenExiting.value) {
    return
  }
  isFullscreenExiting.value = true
}

function onFullscreenAnimationEnd(e: AnimationEvent) {
  if (e.target !== e.currentTarget) {
    return
  }
  if (isFullscreenExiting.value && e.animationName === 'layout-content-fullscreen-out') {
    isFullscreen.value = false
    isFullscreenExiting.value = false
  }
}

function toggleFullscreen() {
  if (isFullscreenExiting.value) {
    return
  }
  if (isFullscreen.value) {
    exitFullscreen()
  } else {
    isFullscreen.value = true
  }
}

function isPaneFixed(pane: RouteResourceMetadata): boolean {
  return pane.fixed || pinnedRouteNames.value.some(p => p.path === pane.path)
}

function savePinnedToStorage() {
  localStorage.setItem(
    import.meta.env.VITE_APP_LOCAL_STORAGE_FIXED_TABS_NAME,
    JSON.stringify([...pinnedRouteNames.value]),
  )
}

function onUnpin() {
  pinnedRouteNames.value = pinnedRouteNames.value.filter(p => p.path !== activeKey.value)
  savePinnedToStorage()
}

function onPin() {
  if (pinnedRouteNames.value.some(p => p.path === activeKey.value)) {
    return
  }
  const route = panes.value.find(p => p.path === activeKey.value)
  if (!route) {
    return
  }
  pinnedRouteNames.value.push(route)
  savePinnedToStorage()
}

function onCloseOthers() {
  const toRemove = panes.value.filter((p) => p.path !== activeKey.value && !isPaneFixed(p))
  toRemove.forEach((p) => incrementRouteCacheVersions(p))
  const removedPages = toRemove.map(p => p.path);
  panes.value = panes.value.filter(p => !removedPages.includes(p.path))
}

function onCloseRight() {
  const idx = panes.value.findIndex((p) => p.path === activeKey.value)
  if (idx < 0) {
    return
  }
  const toRemove = panes.value.slice(idx + 1).filter((p) => !isPaneFixed(p))
  toRemove.forEach(incrementRouteCacheVersions)
  panes.value = panes.value.filter((p, i) => i <= idx || isPaneFixed(p))
}

function onOperateMenuClick(e: { key: string }) {
  if (e.key === 'pin') {
    onPin()
  } else if (e.key === 'unpin') {
    onUnpin()
  } else if (e.key === 'close-others') {
    onCloseOthers()
  } else if (e.key === 'close-right') {
    onCloseRight()
  }
}

function onOpenOperateChange(open: boolean) {
  if (!open) {
    return
  }
  operateItems.value = operateItems.value.filter(
    (item: MenuItemType) => item?.key != null && !HIDDEN_OPERATE_KEYS.includes(String(item.key)),
  )
  if (fixedRouteNames.value.has(activeKey.value)) {
    return
  }
  if (pinnedRouteNames.value.some(p => p.path === activeKey.value)) {
    operateItems.value.unshift({
      key: 'unpin',
      label: globalProperties.$t('layoutContent.unpin'),
      icon: () => iconFontRender('loncra-pin-off'),
    })
  } else {
    operateItems.value.unshift({
      key: 'pin',
      label: globalProperties.$t('layoutContent.pin'),
      icon: () => iconFontRender('loncra-pin'),
    })
  }
}

function onRemoveTab(value: string, action: string) {
  if (action !== 'remove') {
    return
  }
  const pane = panes.value.find((p) => p.path === value)
  if (!pane || isPaneFixed(pane)) {
    return
  }
  const index = panes.value.findIndex((p) => p.path === value)
  const targetRoute = panes.value[index]
  if (targetRoute) {
    incrementRouteCacheVersions(targetRoute)
  }
  const change = panes.value[index - 1]
  if (change && activeKey.value === value) {
    activateTab(change)
  }
  panes.value = panes.value.filter((p) => p.path !== value)
}

watch(
  () => globalProperties.$route.fullPath,
  () => activateTab(menuPrincipalStore.toResourceRouteMetadata(globalProperties.$route)),
)

watch(
  () => i18n.global.locale.value,
  () => panes.value.forEach((p) =>  {
    if (p.dynamicTitle) {
      return
    }
    p.name = getRouteTitle(p.route)
  })
)

onMounted(mounted)

onUnmounted(() => routeCacheVersions.value = {})
</script>

<template>
  <a-layout-content
    class="h-full overflow-hidden"
  >
    <a-flex
      vertical
      :class="[
        'h-full overflow-auto',
        isFullscreen && 'layout-content-fullscreen',
        isFullscreenExiting && 'layout-content-fullscreen-exit',
      ]"
      @animationend="onFullscreenAnimationEnd"
    >
      <a-flex align="center" justify="center" class="layout-content-operation">
        <div class="tool-bar " >
          <a-tabs
            @change="changeTab"
            :items="panes.map(p => ({badge:p.badge, route:p.route, label: p.name, iconString: p.icon, key: p.path, closable: !pinnedRouteNames.some(_p => _p.path === p.path) && !fixedRouteNames.has(p.path) }))"
            type="editable-card"
            :active-key="activeKey"
            hide-add
            @edit="onRemoveTab"
          >
            <template #labelRender="{ item }">
                <a-space>
                  <icon-font
                    v-if="isRoutePageLoading(item.key)"
                    class="icon align"
                    type="loncra-loader"
                    spin
                  />
                  <icon-font
                    v-else
                    class="icon align"
                    :type="item.iconString || 'loncra-file'"
                  />
                  <a-badge :key="item.label" dot :count="messageServerStore.getUnreadQuantityByType(item.route)">
                    <span>{{item.label}}</span>
                  </a-badge>
                </a-space>
            </template>
            <template #leftExtra>
              <div class="mr-xs">
                <a-tooltip :title="$t('common.refresh')">
                  <a-button type="text" @click="reload">
                    <template #icon>
                      <icon-font class="icon align" type="loncra-refresh-cw"/>
                    </template>
                  </a-button>
                </a-tooltip>
                <a-tooltip
                  :title="
                    isFullscreen
                      ? $t('layoutContent.exitFullscreen')
                      : $t('layoutContent.fullscreen')
                  "
                >
                  <a-button type="text" @click="toggleFullscreen">
                    <template #icon>
                      <icon-font
                        class="icon align"
                        :type="isFullscreen ? 'loncra-minimize' : 'loncra-expand'"
                      />
                    </template>
                  </a-button>
                </a-tooltip>
                <a-dropdown
                  :menu="{ items: operateItems }"
                  @menu-click="onOperateMenuClick"
                  @open-change="onOpenOperateChange"
                >
                  <a-button type="text">
                    <template #icon>
                      <icon-font class="icon align" type="loncra-ellipsis"/>
                    </template>
                  </a-button>
                </a-dropdown>
              </div>
            </template>
          </a-tabs>
        </div>
      </a-flex>

      <a-flex vertical flex="1" class="pr-md pl-md">
        <a-spin
          class="size-full-spin"
          :spinning="isRoutePageLoading(globalProperties.$route.fullPath)"
          :description="$t('layoutContent.loading')"
        >
          <router-view v-if="isRouterAlive" v-slot="{ Component, route }">

            <transition name="fade-transform">
              <keep-alive v-if="Component">
                <component :is="Component" :key="getRouteCacheKey(route)"/>
              </keep-alive>
            </transition>
          </router-view>
        </a-spin>
      </a-flex>
      <l-layout-footer/>
    </a-flex>
  </a-layout-content>
</template>
