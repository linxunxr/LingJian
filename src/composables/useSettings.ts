import { reactive, computed } from 'vue'
import { LazyStore } from '@tauri-apps/plugin-store'
import { invoke } from '@tauri-apps/api/core'

/** 一个游戏连接配置（SCF 多游戏路由的一个 profile） */
export interface GameProfile {
  /** 稳定标识（英文/数字/连字符，兼作 keyring kind 后缀）；分库文件名用的是 gameId */
  id: string
  /** 显示名（如“挂机仙途”“灵潮劫”） */
  name: string
  /** SCF 路由的 gameId；空串 = 服务端默认游戏（历史无前缀路径） */
  gameId: string
  scfUrl: string
}

export interface AppSettings {
  profiles: GameProfile[]
  activeProfileId: string
}

const STORE_FILE = 'settings.json'
const store = new LazyStore(STORE_FILE)

/** 全局共享的设置状态（模块级单例） */
export const settings = reactive<AppSettings>({
  profiles: [],
  activeProfileId: '',
})

/** 激活 profile（无 profile 时返回占位空配置） */
export const activeProfile = computed<GameProfile>(() => {
  return (
    settings.profiles.find(p => p.id === settings.activeProfileId) ?? {
      id: '',
      name: '默认',
      gameId: '',
      scfUrl: '',
    }
  )
})

/** 激活 profile 的 API Key（响应式缓存，load/switch 时刷新） */
export const apiKeyState = reactive({ value: '' })

/** gameId 的合法形式：字母、数字、连字符、下划线，不超过 64 个字符 */
const GAME_ID_MAX_LENGTH = 64
const GAME_ID_RE = /^[A-Za-z0-9_-]+$/

/** gameId 不合法时的提示文案（设置页与切换 profile 共用） */
export function invalidGameIdMessage(gameId: string): string {
  return `gameId「${gameId}」不合法：只能包含字母、数字、连字符和下划线，且不超过 ${GAME_ID_MAX_LENGTH} 个字符`
}

/**
 * gameId 是否合法；空串表示「服务端默认游戏」，是合法值。
 *
 * gameId 会拼进分库文件名，含路径分隔符之类的内容会让库文件落到数据目录之外，
 * 所以保存前就拦住。与后端 paths::is_valid_game_id 是同一条规则，改一处要同步另一处。
 */
export function isValidGameId(gameId: string): boolean {
  if (gameId === '') return true
  return gameId.length <= GAME_ID_MAX_LENGTH && GAME_ID_RE.test(gameId)
}

function secretKind(profileId: string): string {
  return profileId ? `scfApiKey:${profileId}` : 'scfApiKey'
}

async function readApiKey(profileId: string): Promise<string> {
  try {
    const own = await invoke<string>('get_secret', { kind: secretKind(profileId) })
    if (own) return own
    // 兼容迁移前：旧 key 只有镜像条目
    return await invoke<string>('get_secret', { kind: 'scfApiKey' })
  } catch {
    return ''
  }
}

/**
 * 从持久化存储加载设置到内存（每次调用都刷新，确保读到最新值）。
 *
 * - profiles/activeProfileId/scfUrl/activeGameId：非敏感，存 settings.json
 * - 每 profile 的 API Key：敏感凭证，存系统钥匙串（kind=scfApiKey:<profileId>）
 *
 * 旧格式迁移：仅有单值 scfUrl（多游戏改造前）时，自动生成默认 profile
 * （id=default，gameId 空 = 服务端默认游戏），并保留镜像键 scfUrl/activeGameId
 * 供 MCP 侧直读。apiKey 曾两度换位置的包袱见 git 历史（411d123）。
 */
export async function loadSettings(): Promise<void> {
  try {
    await invoke('migrate_api_key')
  } catch (e) {
    console.warn('迁移明文 apiKey 失败:', e)
  }
  try {
    const stored = await store.get<GameProfile[]>('profiles')
    if (Array.isArray(stored) && stored.length > 0) {
      settings.profiles = stored
      settings.activeProfileId = (await store.get<string>('activeProfileId')) ?? stored[0].id
    } else {
      // 旧单值格式迁移
      const legacyUrl = (await store.get<string>('scfUrl')) ?? ''
      const legacy: GameProfile = { id: 'default', name: '默认游戏', gameId: '', scfUrl: legacyUrl }
      settings.profiles = [legacy]
      settings.activeProfileId = legacy.id
      if (legacyUrl) {
        await store.set('profiles', settings.profiles)
        await store.set('activeProfileId', settings.activeProfileId)
        await store.save()
      }
    }
    apiKeyState.value = await readApiKey(activeProfile.value.id)
  } catch (e) {
    console.warn('加载设置失败:', e)
  }
}

/** 持久化 profiles 与镜像键（scfUrl/activeGameId 供 MCP 读取） */
export async function saveSettings(): Promise<void> {
  await store.set('profiles', settings.profiles)
  await store.set('activeProfileId', settings.activeProfileId)
  const active = activeProfile.value
  await store.set('scfUrl', active.scfUrl)
  await store.set('activeGameId', active.gameId)
  await store.set('activeProfileIdGame', active.id)
  await store.delete('apiKey').catch(() => {})
  await store.save()
}

/** 保存指定 profile 的 API Key（真实条目 + 激活时同步镜像） */
export async function saveApiKey(profileId: string, key: string): Promise<void> {
  await invoke('set_secret', { kind: secretKind(profileId), value: key })
  if (profileId === activeProfile.value.id) {
    apiKeyState.value = key
    // 镜像条目：MCP/旧 Rust 逻辑直读 scfApiKey
    await invoke('set_secret', { kind: 'scfApiKey', value: key })
  }
}

/**
 * 切换激活 profile：写镜像键 + 后端重开分库（lingjian-<gameId>.db）。
 * 调用方（视图层）负责在切换后刷新列表类数据。
 */
export async function switchProfile(profileId: string): Promise<void> {
  const target = settings.profiles.find(p => p.id === profileId)
  if (!target) return
  // 先于任何落盘动作校验：否则非法 gameId 会先被写进镜像键，再被后端拒绝
  if (!isValidGameId(target.gameId)) throw new Error(invalidGameIdMessage(target.gameId))
  settings.activeProfileId = profileId
  await saveSettings()
  apiKeyState.value = await readApiKey(profileId)
  await invoke('set_secret', { kind: 'scfApiKey', value: apiKeyState.value })
  await invoke('set_active_game', { gameId: target.gameId || null })
}

/** 设置是否完整（用于判断能否发起分析） */
export function isSettingsComplete(): boolean {
  return (
    activeProfile.value.scfUrl.trim() !== '' &&
    apiKeyState.value.trim() !== ''
  )
}

/** 当前连接参数快照（调用 Scf 命令时的统一入口，含 gameId 维度） */
export function getConn(): { scfUrl: string; apiKey: string; gameId: string } {
  return {
    scfUrl: activeProfile.value.scfUrl,
    apiKey: apiKeyState.value,
    gameId: activeProfile.value.gameId,
  }
}

/** 提供响应式 settings 引用（组合式 API 入口） */
export function useSettings() {
  return {
    settings,
    activeProfile,
    apiKeyState,
    getConn,
    loadSettings,
    saveSettings,
    saveApiKey,
    switchProfile,
    isSettingsComplete,
    isValidGameId,
    invalidGameIdMessage,
  }
}
