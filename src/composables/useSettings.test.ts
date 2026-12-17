import { beforeEach, describe, expect, it, vi } from 'vitest'

// LazyStore 在模块加载时即实例化，必须整体 mock 掉
const storeData = vi.hoisted(() => new Map<string, unknown>())
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/plugin-store', () => ({
  LazyStore: class {
    get = vi.fn(async (key: string) => storeData.get(key))
    set = vi.fn(async (key: string, value: unknown) => {
      storeData.set(key, value)
    })
    delete = vi.fn(async (key: string) => storeData.delete(key))
    save = vi.fn(async () => {})
  },
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

import {
  activeProfile,
  apiKeyState,
  getConn,
  isSettingsComplete,
  isValidGameId,
  loadSettings,
  saveApiKey,
  saveSettings,
  settings,
  switchProfile,
} from './useSettings'

const mockedInvoke = vi.mocked(invoke)

beforeEach(() => {
  storeData.clear()
  mockedInvoke.mockReset()
  settings.profiles = []
  settings.activeProfileId = ''
  apiKeyState.value = ''
})

describe('loadSettings', () => {
  it('profiles 格式：读 profiles + 激活 profile 的钥匙串 key', async () => {
    storeData.set('profiles', [
      { id: 'poi', name: '挂机仙途', gameId: '', scfUrl: 'http://poi.example' },
      { id: 'qitide', name: '灵潮劫', gameId: 'qitide', scfUrl: 'http://qitide.example' },
    ])
    storeData.set('activeProfileId', 'qitide')
    mockedInvoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'migrate_api_key') return { keyringReady: true, migrated: false }
      if (cmd === 'get_secret' && args?.kind === 'scfApiKey:qitide') return 'key-q'
      throw new Error(`unexpected command: ${cmd} ${JSON.stringify(args)}`)
    })

    await loadSettings()

    expect(activeProfile.value.id).toBe('qitide')
    expect(getConn()).toEqual({ scfUrl: 'http://qitide.example', apiKey: 'key-q', gameId: 'qitide' })
  })

  it('旧单值格式自动迁移为默认 profile', async () => {
    storeData.set('scfUrl', 'http://legacy.example')
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'migrate_api_key') return { keyringReady: true, migrated: false }
      if (cmd === 'get_secret') return 'legacy-key'
      throw new Error(`unexpected command: ${cmd}`)
    })

    await loadSettings()

    expect(settings.profiles).toHaveLength(1)
    expect(activeProfile.value.id).toBe('default')
    expect(activeProfile.value.gameId).toBe('')
    // 迁移结果已持久化
    expect(storeData.get('profiles')).toHaveLength(1)
    expect(storeData.get('activeProfileId')).toBe('default')
    expect(apiKeyState.value).toBe('legacy-key')
  })

  it('迁移命令失败不阻断加载', async () => {
    storeData.set('scfUrl', 'http://scf.example')
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'migrate_api_key') throw new Error('keyring unavailable')
      if (cmd === 'get_secret') return ''
      throw new Error(`unexpected command: ${cmd}`)
    })

    await loadSettings()

    expect(activeProfile.value.scfUrl).toBe('http://scf.example')
    expect(apiKeyState.value).toBe('')
  })

  it('缺失的键回退为空', async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'migrate_api_key') return { keyringReady: false, migrated: false }
      if (cmd === 'get_secret') return ''
      throw new Error(`unexpected command: ${cmd}`)
    })

    await loadSettings()

    expect(activeProfile.value.scfUrl).toBe('')
    expect(apiKeyState.value).toBe('')
  })
})

describe('saveSettings', () => {
  it('profiles 落 store 且镜像键 scfUrl/activeGameId 同步（MCP 直读）', async () => {
    settings.profiles = [
      { id: 'poi', name: '挂机仙途', gameId: '', scfUrl: 'http://a.example' },
      { id: 'qitide', name: '灵潮劫', gameId: 'qitide', scfUrl: 'http://b.example' },
    ]
    settings.activeProfileId = 'qitide'

    await saveSettings()

    expect(storeData.get('profiles')).toHaveLength(2)
    expect(storeData.get('activeProfileId')).toBe('qitide')
    // 镜像键 = 激活 profile 的连接参数
    expect(storeData.get('scfUrl')).toBe('http://b.example')
    expect(storeData.get('activeGameId')).toBe('qitide')
    expect(storeData.has('apiKey')).toBe(false)
  })
})

describe('switchProfile', () => {
  it('切换激活：钥匙串镜像覆写 + 后端重开分库', async () => {
    settings.profiles = [
      { id: 'poi', name: 'poi', gameId: '', scfUrl: 'http://a.example' },
      { id: 'qitide', name: 'qi', gameId: 'qitide', scfUrl: 'http://b.example' },
    ]
    settings.activeProfileId = 'poi'
    mockedInvoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_secret' && args?.kind === 'scfApiKey:qitide') return 'key-q'
      if (cmd === 'set_secret') return undefined
      if (cmd === 'set_active_game') return undefined
      throw new Error(`unexpected command: ${cmd}`)
    })

    await switchProfile('qitide')

    expect(settings.activeProfileId).toBe('qitide')
    expect(apiKeyState.value).toBe('key-q')
    // 分库切换命令带了 gameId（空 gameId 传 null 落默认库）
    expect(mockedInvoke).toHaveBeenCalledWith('set_active_game', { gameId: 'qitide' })
    // 镜像 key 同步
    expect(mockedInvoke).toHaveBeenCalledWith('set_secret', { kind: 'scfApiKey', value: 'key-q' })
    expect(storeData.get('activeGameId')).toBe('qitide')
  })

  it('gameId 不合法时在任何落盘动作之前拒绝', async () => {
    settings.profiles = [
      { id: 'poi', name: 'poi', gameId: '', scfUrl: 'http://a.example' },
      { id: 'evil', name: 'evil', gameId: '../../escape', scfUrl: 'http://b.example' },
    ]
    settings.activeProfileId = 'poi'

    await expect(switchProfile('evil')).rejects.toThrow('gameId')

    // 激活项未变，没有写镜像键，也没有调后端
    expect(settings.activeProfileId).toBe('poi')
    expect(storeData.has('activeGameId')).toBe(false)
    expect(mockedInvoke).not.toHaveBeenCalled()
  })
})

describe('isValidGameId', () => {
  it('空串与字母/数字/连字符/下划线合法，64 个字符为上限', () => {
    expect(isValidGameId('')).toBe(true)
    expect(isValidGameId('qitide')).toBe(true)
    expect(isValidGameId('Game_01-x')).toBe(true)
    expect(isValidGameId('x'.repeat(64))).toBe(true)
  })

  it('路径分隔符、点、空白、非 ASCII 与超长一律拒绝', () => {
    for (const bad of ['../../escape', 'a/b', 'a\\b', '..', 'a.b', 'a b', '游戏', 'x'.repeat(65)]) {
      expect(isValidGameId(bad), bad).toBe(false)
    }
  })
})

describe('saveApiKey', () => {
  it('激活 profile：真实条目 + 镜像条目双写', async () => {
    settings.profiles = [{ id: 'poi', name: 'poi', gameId: '', scfUrl: 'http://a' }]
    settings.activeProfileId = 'poi'
    mockedInvoke.mockImplementation(async () => undefined)

    await saveApiKey('poi', 'key-x')

    expect(mockedInvoke).toHaveBeenCalledWith('set_secret', { kind: 'scfApiKey:poi', value: 'key-x' })
    expect(mockedInvoke).toHaveBeenCalledWith('set_secret', { kind: 'scfApiKey', value: 'key-x' })
    expect(apiKeyState.value).toBe('key-x')
  })
})

describe('isSettingsComplete', () => {
  it('任一项为空即未完成', async () => {
    settings.profiles = [{ id: 'poi', name: 'poi', gameId: '', scfUrl: '' }]
    settings.activeProfileId = 'poi'
    apiKeyState.value = 'key'
    expect(isSettingsComplete()).toBe(false)

    settings.profiles[0].scfUrl = 'http://scf.example'
    apiKeyState.value = ''
    expect(isSettingsComplete()).toBe(false)

    apiKeyState.value = 'key'
    expect(isSettingsComplete()).toBe(true)
  })
})
