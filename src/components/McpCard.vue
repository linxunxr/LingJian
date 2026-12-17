<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'

interface McpStatus {
  enabled: boolean
  running: boolean
  port: number
  listeningUrl: string | null
  allowWrite: boolean
  lastError: string | null
}

const status = ref<McpStatus | null>(null)
const enabled = ref(false)
const port = ref(3920)
const allowWrite = ref(false)
const applying = ref(false)
const message = ref<string | null>(null)
const messageType = ref<'success' | 'error'>('success')
const copied = ref(false)

const zcodeConfig = computed(
  () => `"lingjian": {\n  "type": "http",\n  "url": "http://127.0.0.1:${port.value}/mcp"\n}`,
)

async function refresh() {
  try {
    syncFromStatus(await invoke<McpStatus>('mcp_status'))
  } catch (e) {
    showMessage(`状态查询失败: ${e}`, 'error')
  }
}

/** 用后端返回的状态回填表单，保证 UI 与持久化一致（保存失败时不显示假状态） */
function syncFromStatus(s: McpStatus) {
  status.value = s
  enabled.value = s.enabled
  port.value = s.port
  allowWrite.value = s.allowWrite
}

/**
 * 保存并应用 MCP 配置。
 * 开关勾选即触发（端口取已持久化值，避免输入框里改了一半的值干扰），
 * 端口修改仍走「应用配置」按钮。
 */
async function applyConfig(cfg: { enabled: boolean; port: number; allowWrite: boolean }) {
  applying.value = true
  message.value = null
  try {
    // mcp_set_config 在启动失败（端口被占等）时直接报错，成功即运行或已关闭
    syncFromStatus(await invoke<McpStatus>('mcp_set_config', cfg))
    showMessage(
      status.value!.running ? `已启动，监听 ${status.value!.listeningUrl}` : 'MCP 已关闭',
      'success',
    )
  } catch (e) {
    showMessage(typeof e === 'string' ? e : String(e), 'error')
    // 失败后回读磁盘状态回填表单，避免勾选态与实际持久化不一致
    await refresh()
  } finally {
    applying.value = false
  }
}

/** 开关变化立即保存生效（端口用最近一次持久化值） */
function onToggleChange() {
  applyConfig({
    enabled: enabled.value,
    port: status.value?.port ?? port.value,
    allowWrite: allowWrite.value,
  })
}

async function onApply() {
  await applyConfig({
    enabled: enabled.value,
    port: port.value,
    allowWrite: allowWrite.value,
  })
}

async function onCopyConfig() {
  try {
    await navigator.clipboard.writeText(zcodeConfig.value)
    copied.value = true
    setTimeout(() => (copied.value = false), 2000)
  } catch {
    showMessage('复制失败，请手动选择下方文本', 'error')
  }
}

function showMessage(text: string, type: 'success' | 'error') {
  message.value = text
  messageType.value = type
  if (type !== 'error') {
    setTimeout(() => (message.value = null), 4000)
  }
}

onMounted(refresh)
</script>

<template>
  <section class="card mcp-card">
    <h3 class="card-title">MCP / AI 接入</h3>

    <div v-if="status" class="info-row">
      <span class="info-label">运行状态</span>
      <span :class="['mode-badge', status.running ? 'on' : 'off']">
        {{ status.running ? '运行中' : '已停止' }}
      </span>
      <span v-if="status.running" class="info-url">{{ status.listeningUrl }}</span>
    </div>
    <p v-if="status?.enabled && !status?.running && status?.lastError" class="message error">
      启动失败：{{ status.lastError }}（可在下方修改端口后重试）
    </p>

    <div class="field">
      <label class="switch-row">
        <input v-model="enabled" type="checkbox" class="switch-input" :disabled="applying" @change="onToggleChange" />
        <span class="switch-label">开放 MCP 服务（供 ZCode 等 AI 工具查询分析结果）</span>
      </label>
      <p class="field-hint switch-hint">勾选即保存生效，无需点击应用配置</p>
    </div>

    <div class="field">
      <label class="switch-row">
        <input v-model="allowWrite" type="checkbox" class="switch-input" :disabled="applying" @change="onToggleChange" />
        <span class="switch-label">允许写操作（AI 评论 / 改标签 / 关闭 Issue，经 SCF 代理回写 GitHub）</span>
      </label>
      <p class="field-hint switch-hint">默认关闭；勾选即保存生效。写操作由本机代理转发 SCF 服务端执行，请确认信任调用方</p>
    </div>

    <div class="field">
      <label class="field-label">端口</label>
      <input
        v-model.number="port"
        type="number"
        min="1"
        max="65535"
        class="field-input port-input"
      />
      <p class="field-hint">仅监听本机 127.0.0.1，修改后点击应用立即生效</p>
    </div>

    <div class="actions">
      <button class="action-btn" :disabled="applying" @click="onApply">
        {{ applying ? '应用中...' : '应用配置' }}
      </button>
      <button class="action-btn" @click="onCopyConfig">
        {{ copied ? '✓ 已复制' : '复制 ZCode 配置片段' }}
      </button>
    </div>

    <p v-if="message" :class="['message', messageType]">{{ message }}</p>

    <div class="hint">
      <p>
        将配置片段加入 ZCode 用户配置（~/.zcode/cli/config.json 的 mcp.servers）后，
        即可在任意 ZCode 会话中查询灵鉴的分析结果。
      </p>
      <p>
        查询类：<code>list_issues</code> <code>list_remote_issues</code> <code>issue_stats</code>
        <code>get_report</code> <code>get_report_screenshots</code> <code>analyze_report</code>
        <code>query_logs</code> <code>sync_latest</code>（同步远端上报）
      </p>
      <p>
        回写类（需开启「允许写操作」）：<code>close_issue</code>（可传解决版本号，与界面
        关单同流程）<code>reopen_issue</code> <code>add_comment</code>
        <code>update_labels</code>
      </p>
    </div>
  </section>
</template>

<style scoped>
.mcp-card {
  margin-bottom: 1rem;
}

.card-title {
  font-size: 0.9rem;
  font-weight: 600;
  color: var(--color-text);
  margin-bottom: 0.875rem;
}

.info-row {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 0.375rem 0;
  margin-bottom: 0.5rem;
}

.info-label {
  flex-shrink: 0;
  width: 70px;
  font-size: 0.75rem;
  color: var(--color-text-muted);
}

.info-url {
  font-size: 0.75rem;
  color: var(--color-text-muted);
  font-family: var(--font-mono);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.mode-badge {
  display: inline-block;
  padding: 0.125rem 0.5rem;
  border-radius: var(--radius-sm);
  font-size: 0.7rem;
  font-weight: 600;
}

.mode-badge.on {
  background-color: rgba(34, 197, 94, 0.15);
  color: var(--color-success);
}

.mode-badge.off {
  background-color: var(--color-surface-alt);
  color: var(--color-text-muted);
}

.field {
  margin-bottom: 0.75rem;
}

.switch-row {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  cursor: pointer;
}

/* 原生 checkbox 高分屏下偏小，放大到与开关文字同高改善可点性 */
.switch-input {
  width: 1rem;
  height: 1rem;
  flex-shrink: 0;
  accent-color: var(--color-primary);
  cursor: pointer;
}

.switch-label {
  font-size: 0.8125rem;
  color: var(--color-text);
}

.field-label {
  display: block;
  font-size: 0.75rem;
  color: var(--color-text-muted);
  margin-bottom: 0.25rem;
}

.field-input {
  padding: 0.5rem 0.75rem;
  background-color: var(--color-bg);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-sm);
  color: var(--color-text);
  font-size: 0.8125rem;
  font-family: var(--font-mono);
}

.port-input {
  width: 120px;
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

/* 开关的说明与开关文字对齐（checkbox 1rem + gap 0.5rem） */
.switch-hint {
  padding-left: 1.5rem;
}

.actions {
  display: flex;
  gap: 0.5rem;
}

.action-btn {
  padding: 0.375rem 0.875rem;
  background-color: var(--color-surface-alt);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-sm);
  color: var(--color-text);
  font-size: 0.75rem;
  font-weight: 500;
}

.action-btn:hover:not(:disabled) {
  border-color: var(--color-primary);
  color: var(--color-primary);
}

.action-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.message {
  margin-top: 0.625rem;
  font-size: 0.75rem;
}

.message.success {
  color: var(--color-success);
}

.message.error {
  color: var(--color-danger);
}

.hint {
  margin-top: 0.75rem;
  padding-top: 0.75rem;
  border-top: 1px solid var(--color-border);
  font-size: 0.7rem;
  color: var(--color-text-muted);
  line-height: 1.7;
}

.hint p + p {
  margin-top: 0.25rem;
}

.hint code {
  font-family: var(--font-mono);
  font-size: 0.68rem;
  padding: 0.05rem 0.3rem;
  background-color: var(--color-surface-alt);
  border-radius: 3px;
}
</style>
