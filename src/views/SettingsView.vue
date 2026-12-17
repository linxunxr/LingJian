<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { getVersion } from '@tauri-apps/api/app'
import {
  useSettings,
  saveSettings,
  saveApiKey,
  switchProfile,
  isValidGameId,
  invalidGameIdMessage,
} from '@/composables/useSettings'
import type { GameProfile } from '@/composables/useSettings'
import UpdateCard from '@/components/UpdateCard.vue'
import DataCard from '@/components/DataCard.vue'
import McpCard from '@/components/McpCard.vue'

const { settings, activeProfile, apiKeyState, loadSettings } = useSettings()

// 应用版本号（来自 Tauri 打包元数据，与首页 / 更新器共用单一数据源）
const appVersion = ref('')

const saving = ref(false)
const saved = ref(false)
const error = ref<string | null>(null)

// SCF 验证状态
const verifyingScf = ref(false)
const scfResult = ref<{ ok: boolean; msg: string } | null>(null)

/** 当前正在编辑的 profile（默认跟随激活项，可点击其他项查看） */
const editingId = ref('')
const editing = computed<GameProfile>(
  () => settings.profiles.find(p => p.id === editingId.value) ?? activeProfile.value,
)

/** 编辑中的 API Key 明文（不随 profile 切换回填，避免误改他档） */
const editingApiKey = ref('')

function selectProfile(id: string) {
  editingId.value = id
  editingApiKey.value = ''
  scfResult.value = null
}

async function persistProfile() {
  // gameId 会拼进分库文件名：不合法的先拦在保存之前，否则重启后会静默退回默认库
  const gameId = editing.value.gameId.trim()
  if (!isValidGameId(gameId)) {
    saved.value = false
    error.value = invalidGameIdMessage(gameId)
    return
  }
  editing.value.gameId = gameId
  saving.value = true
  saved.value = false
  error.value = null
  try {
    await saveSettings()
    if (editingApiKey.value.trim()) {
      await saveApiKey(editing.value.id, editingApiKey.value.trim())
      editingApiKey.value = ''
    }
    saved.value = true
    setTimeout(() => (saved.value = false), 2000)
  } catch (e) {
    error.value = typeof e === 'string' ? e : String(e)
  } finally {
    saving.value = false
  }
}

async function addProfile() {
  const n = settings.profiles.length + 1
  const used = new Set(settings.profiles.map(p => p.id))
  let id = `game${n}`
  for (let i = n; used.has(id); i++) id = `game${i}`
  settings.profiles.push({ id, name: `游戏 ${n}`, gameId: '', scfUrl: '' })
  editingId.value = id
  editingApiKey.value = ''
  await saveSettings()
}

async function removeProfile() {
  if (settings.profiles.length <= 1) return
  const id = editing.value.id
  const idx = settings.profiles.findIndex(p => p.id === id)
  if (idx < 0) return
  settings.profiles.splice(idx, 1)
  if (settings.activeProfileId === id) {
    settings.activeProfileId = settings.profiles[0].id
    await switchProfile(settings.activeProfileId)
  }
  editingId.value = settings.profiles[Math.min(idx, settings.profiles.length - 1)].id
  await saveSettings()
}

async function activateEditing() {
  if (editing.value.id === activeProfile.value.id) return
  await switchProfile(editing.value.id)
  editingApiKey.value = ''
}

async function verifyScf() {
  verifyingScf.value = true
  scfResult.value = null
  try {
    // 验证前先保存，避免「测试的是旧配置」
    await persistProfile()
    await invoke('test_scf_endpoint', {
      scfUrl: editing.value.scfUrl,
      apiKey: apiKeyFor(editing.value.id),
      gameId: editing.value.gameId || null,
    })
    scfResult.value = { ok: true, msg: '端点连通，鉴权配置正确（已保存）' }
  } catch (e) {
    scfResult.value = { ok: false, msg: typeof e === 'string' ? e : String(e) }
  } finally {
    verifyingScf.value = false
  }
}

function apiKeyFor(profileId: string): string {
  return profileId === activeProfile.value.id ? apiKeyState.value : editingApiKey.value
}

onMounted(async () => {
  await loadSettings()
  editingId.value = activeProfile.value.id
  appVersion.value = await getVersion()
})
</script>

<template>
  <div class="settings">
    <h2 class="settings-title">设置</h2>
    <p class="settings-hint">
      API Key 加密存储于系统凭据管理器（钥匙串），SCF URL 存于本机配置文件；每个游戏一个连接配置，切换后列表/缓存随游戏分库隔离
    </p>

    <section class="card">
      <h3 class="card-title">游戏连接（SCF 多游戏路由）</h3>

      <div class="profile-tabs">
        <button
          v-for="p in settings.profiles"
          :key="p.id"
          :class="['profile-tab', { active: p.id === editing.id, live: p.id === activeProfile.id }]"
          @click="selectProfile(p.id)"
        >
          {{ p.name || p.id }}
          <span v-if="p.id === activeProfile.id" class="live-dot" title="当前激活">●</span>
        </button>
        <button class="profile-tab add" @click="addProfile">＋ 新增</button>
      </div>

      <div class="field">
        <label class="field-label">显示名</label>
        <input v-model="editing.name" type="text" class="field-input" placeholder="如：灵潮劫" />
      </div>
      <div class="field">
        <label class="field-label">gameId（SCF 路由标识，留空 = 服务端默认游戏）</label>
        <input v-model="editing.gameId" type="text" class="field-input" placeholder="如：qitide" />
      </div>
      <div class="field">
        <label class="field-label">URL</label>
        <input v-model="editing.scfUrl" type="text" class="field-input" placeholder="https://xxxx.tencentscf.com" />
      </div>
      <div class="field">
        <label class="field-label">API Key</label>
        <input
          v-model="editingApiKey"
          type="password"
          class="field-input"
          :placeholder="editing.id === activeProfile.id && apiKeyState ? '已保存（输入以更换）' : '端点鉴权密钥'"
        />
        <p class="field-hint">同一个 API Key 同时用于解析 Issue 和下载日志，保存后写入系统凭据管理器</p>
      </div>
      <div class="verify-row">
        <button
          v-if="editing.id !== activeProfile.id"
          class="verify-btn primary"
          @click="activateEditing"
        >
          切换为当前游戏
        </button>
        <button class="verify-btn" :disabled="verifyingScf" @click="verifyScf">
          {{ verifyingScf ? '测试中...' : '测试下载' }}
        </button>
        <button class="save-btn" :disabled="saving" @click="persistProfile">
          {{ saving ? '保存中...' : '保存设置' }}
        </button>
        <button
          v-if="settings.profiles.length > 1"
          class="verify-btn danger"
          @click="removeProfile"
        >
          删除
        </button>
        <span v-if="scfResult" :class="['verify-result', scfResult.ok ? 'ok' : 'fail']">
          {{ scfResult.ok ? '✓' : '✗' }} {{ scfResult.msg }}
        </span>
        <span v-else-if="saved" class="saved-tip">✓ 已保存</span>
        <span v-else-if="error" class="error-tip">{{ error }}</span>
      </div>
    </section>

    <McpCard />

    <div class="card-row">
      <section class="card about">
        <h3 class="card-title">关于</h3>
        <p>灵鉴 LingJian v{{ appVersion }}</p>
        <p class="muted">多游戏日志分析工具</p>
        <p class="muted">支持 Issue 日志拉取分析与鸿蒙应用本地日志导入</p>
      </section>

      <DataCard />
    </div>

    <UpdateCard />
  </div>
</template>

<style scoped>
.settings {
  width: 100%;
  max-width: 860px;
  margin: 0 auto;
  flex-shrink: 0;
}

/* 关于 + 数据管理双栏：缩短纵向长度，窄窗口自动退化为单列。
   两卡片等高（默认 stretch），避免内容少的一侧底部塌陷 */
.card-row {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 1rem;
  margin-bottom: 1rem;
}

.card-row .card {
  margin-bottom: 0;
}

@media (max-width: 720px) {
  .card-row {
    grid-template-columns: 1fr;
  }
}

.settings-title {
  font-size: 1.125rem;
  font-weight: 700;
  color: var(--color-text-bright);
  margin-bottom: 0.25rem;
}

.settings-hint {
  font-size: 0.7rem;
  color: var(--color-text-muted);
  margin-bottom: 1.25rem;
}

.card {
  background-color: var(--color-surface);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  padding: 1.125rem 1.25rem;
  margin-bottom: 1rem;
}

.card-title {
  font-size: 0.9rem;
  font-weight: 600;
  color: var(--color-text);
  margin-bottom: 0.875rem;
}

.profile-tabs {
  display: flex;
  flex-wrap: wrap;
  gap: 0.375rem;
  margin-bottom: 0.875rem;
}

.profile-tab {
  padding: 0.3rem 0.75rem;
  background-color: var(--color-surface-alt);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-sm);
  color: var(--color-text-muted);
  font-size: 0.75rem;
  cursor: pointer;
}

.profile-tab.active {
  color: var(--color-text-bright);
  border-color: var(--color-primary);
}

.profile-tab .live-dot {
  color: var(--color-success);
  margin-left: 0.25rem;
  font-size: 0.625rem;
}

.profile-tab.add {
  border-style: dashed;
}

.field {
  margin-bottom: 0.75rem;
}

.field:last-child {
  margin-bottom: 0;
}

.field-label {
  display: block;
  font-size: 0.75rem;
  color: var(--color-text-muted);
  margin-bottom: 0.25rem;
}

.field-input {
  width: 100%;
  padding: 0.5rem 0.75rem;
  background-color: var(--color-bg);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-sm);
  color: var(--color-text);
  font-size: 0.8125rem;
  font-family: var(--font-mono);
}

.field-input:focus {
  outline: none;
  border-color: var(--color-primary);
}

.field-hint {
  margin-top: 0.25rem;
  font-size: 0.7rem;
  color: var(--color-text-muted);
}

/* 卡片内操作行：按钮同高并排，右侧留验证/保存结果 */
.verify-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0.625rem;
  margin-top: 0.625rem;
}

.verify-row .save-btn {
  padding: 0.375rem 1rem;
  font-size: 0.75rem;
}

.verify-btn {
  padding: 0.375rem 0.875rem;
  background-color: var(--color-surface-alt);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-sm);
  color: var(--color-text);
  font-size: 0.75rem;
  font-weight: 500;
}

.verify-btn:hover:not(:disabled) {
  border-color: var(--color-primary);
  color: var(--color-primary);
}

.verify-btn.primary {
  border-color: var(--color-primary);
  color: var(--color-primary);
}

.verify-btn.danger:hover {
  border-color: var(--color-danger);
  color: var(--color-danger);
}

.verify-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.verify-result {
  font-size: 0.75rem;
}

.verify-result.ok {
  color: var(--color-success);
}

.verify-result.fail {
  color: var(--color-danger);
}

.save-btn {
  padding: 0.5rem 1.25rem;
  background-color: var(--color-primary);
  color: #fff;
  border: none;
  border-radius: var(--radius-md);
  font-size: 0.8125rem;
  font-weight: 500;
}

.save-btn:hover:not(:disabled) {
  background-color: var(--color-primary-hover);
}

.save-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.saved-tip {
  color: var(--color-success);
  font-size: 0.75rem;
}

.error-tip {
  color: var(--color-danger);
  font-size: 0.75rem;
}

.about {
  font-size: 0.8125rem;
  color: var(--color-text);
  line-height: 1.6;
}

.muted {
  color: var(--color-text-muted);
  font-size: 0.75rem;
}
</style>
