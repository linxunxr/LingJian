import { reactive, readonly } from 'vue'
import { invoke } from '@tauri-apps/api/core'

import type { IssueActionResponse, IssueList, IssueListItem } from '@/types'
import { getConn } from './useSettings'

type IssueState = 'open' | 'closed' | 'all'

/** 预设标签（一期硬编码，后续可配置化；IssueList 与 AnalyzeView 共用） */
export const PRESET_LABELS = ['已修复', '无法复现', '高优先级', '待验证'] as const

/** 各状态 Issue 数（tab 徽标；all = open + closed） */
export interface IssueCounts {
  open: number
  closed: number
  all: number
}

/** 下载缺失日志的结果（download_missing_reports 返回） */
export interface DownloadMissingResult {
  downloaded: number
  skipped: number
  failed: string[]
}

interface IssuesState {
  /** 当前列表（跨页累积） */
  issues: IssueListItem[]
  loading: boolean
  loadingMore: boolean
  error: string | null
  /** 当前状态筛选 tab */
  state: IssueState
  /** 当前已加载页码 */
  page: number
  /** 是否还有更多 */
  hasMore: boolean
  /** 是否已初始化（避免重复首拉） */
  loaded: boolean
  /** 正在操作的 Issue 编号（防重复点击，禁用对应行按钮） */
  actingNumber: number | null
  /** 操作错误（独立于列表加载错误，便于菜单内提示） */
  actionError: string | null
  /** 当前列表是否来自本地缓存（后台回源在下次打开时生效） */
  fromCache: boolean
  /** 缓存最近一次回源时间（ISO 8601；展示"更新于 X 前"用） */
  cachedAt: string | null
  /** 各状态 Issue 数（tab 徽标；null = 尚未加载） */
  counts: IssueCounts | null
  /** 下载缺失日志进行中（按钮禁用与文案用） */
  downloading: boolean
  /** 最近一次下载缺失日志的结果（downloaded/skipped/failed 摘要） */
  downloadResult: string | null
}

const state = reactive<IssuesState>({
  issues: [],
  loading: false,
  loadingMore: false,
  error: null,
  state: 'open',
  page: 0,
  hasMore: false,
  loaded: false,
  actingNumber: null,
  actionError: null,
  fromCache: false,
  cachedAt: null,
  counts: null,
  downloading: false,
  downloadResult: null,
})

/** 重置列表到初始状态（切换 tab / 手动刷新时用） */
function resetList() {
  state.issues = []
  state.page = 0
  state.hasMore = false
  state.loaded = false
}

/** 刷新各状态 Issue 计数（tab 徽标；失败静默——徽标缺失不影响主流程） */
export async function refreshCounts(): Promise<void> {
  try {
    state.counts = await invoke<IssueCounts>('issue_counts')
  } catch {
    // 计数是辅助信息，失败保持旧值
  }
}

/**
 * 拉取第一页（或重新拉取）。
 * 配置不完整时静默跳过，不报错（首页会显示配置提示）。
 *
 * 默认缓存优先（本地库秒开 + 后台静默回源）；refresh=true 强制回源
 * （手动刷新/切 tab），回源失败降级返回缓存。
 */
export async function loadIssues(opts?: { refresh?: boolean }): Promise<void> {
  // 配置不完整：静默跳过（首页已有配置提示横幅）
  if (!getConn().scfUrl.trim() || !getConn().apiKey.trim()) {
    return
  }
  const refresh = opts?.refresh ?? false

  resetList()
  state.loading = true
  state.error = null

  try {
    const result = await invoke<IssueList>('list_issues', {
      state: state.state,
      page: 1,
      refresh,
      scfUrl: getConn().scfUrl,
      apiKey: getConn().apiKey,
      gameId: getConn().gameId || null,
    })
    // 防御：SCF 返回异常结构时兜底为空数组，避免 v-for 遍历 undefined 崩溃
    state.issues = Array.isArray(result.issues) ? result.issues : []
    state.page = result.page ?? 1
    state.hasMore = !!result.hasMore
    state.fromCache = !!result.fromCache
    state.cachedAt = result.cachedAt ?? null
    state.loaded = true
    // 计数与列表并行无依赖，放 finally 前单独拉，失败不掩盖列表结果
    void refreshCounts()
  } catch (e) {
    state.error = typeof e === 'string' ? e : String(e)
  } finally {
    state.loading = false
  }
}

/** 切换状态 tab（未处理 / 全部），切换后强制回源重拉 */
export async function switchState(s: IssueState): Promise<void> {
  if (s === state.state) return
  state.state = s
  await loadIssues({ refresh: true })
}

/** 加载下一页（追加到列表末尾；翻页读本地库，不打网络） */
export async function loadMore(): Promise<void> {
  if (!state.hasMore || state.loadingMore) return

  state.loadingMore = true
  state.error = null

  try {
    const nextPage = state.page + 1
    const result = await invoke<IssueList>('list_issues', {
      state: state.state,
      page: nextPage,
      scfUrl: getConn().scfUrl,
      apiKey: getConn().apiKey,
      gameId: getConn().gameId || null,
    })
    if (Array.isArray(result.issues)) {
      state.issues.push(...result.issues)
    }
    state.page = result.page ?? nextPage
    state.hasMore = !!result.hasMore
  } catch (e) {
    state.error = typeof e === 'string' ? e : String(e)
  } finally {
    state.loadingMore = false
  }
}/**
 * 对指定 Issue 执行操作（关闭/重开/评论/标签）。
 *
 * 成功后**乐观更新**本地列表对应项的 state/labels，不重拉整个列表。
 * 模块内直接改 state.issues（对外 readonly 不影响，因为 readonly 只约束外部引用）。
 *
 * @param number Issue 编号
 * @param action close / reopen / comment / setLabels
 * @param opts.body 评论内容（action=comment 时）
 * @param opts.labels 标签数组（action=setLabels 时，整体替换）
 */
export async function actOnIssue(
  number: number,
  action: 'close' | 'reopen' | 'comment' | 'setLabels',
  opts?: { body?: string; labels?: string[] },
): Promise<boolean> {
  state.actionError = null
  state.actingNumber = number

  try {
    const result = await invoke<IssueActionResponse>('act_on_issue', {
      number,
      action,
      body: opts?.body,
      labels: opts?.labels,
      scfUrl: getConn().scfUrl,
      apiKey: getConn().apiKey,
      gameId: getConn().gameId || null,
    })

    // 乐观更新本地列表项
    const item = state.issues.find(i => i.number === number)
    if (item) {
      if (typeof result.state === 'string') item.state = result.state
      if (Array.isArray(result.labels)) item.labels = result.labels
    }
    // 关闭/重开改变了 open/closed 计数，同步刷新徽标
    if (typeof result.state === 'string') void refreshCounts()
    return true
  } catch (e) {
    state.actionError = typeof e === 'string' ? e : String(e)
    return false
  } finally {
    state.actingNumber = null
  }
}

/** 清除操作错误提示 */
export function clearActionError() {
  state.actionError = null
}

/** 重置状态到初始（测试用；运行时状态是模块级单例，跨用例需显式清理） */
export function resetIssuesState() {
  Object.assign(state, {
    issues: [],
    loading: false,
    loadingMore: false,
    error: null,
    state: 'open' as IssueState,
    page: 0,
    hasMore: false,
    loaded: false,
    actingNumber: null,
    actionError: null,
    fromCache: false,
    cachedAt: null,
    counts: null,
    downloading: false,
    downloadResult: null,
  })
}

/**
 * 下载缺失日志（软件本体的下载入口，MCP 侧只读不下载）。
 * 增量同步列表镜像后逐条下载本地没有的日志（默认当前 tab 状态），
 * 完成后刷新列表与计数。结果摘要写入 downloadResult 供界面提示。
 */
export async function downloadMissing(): Promise<void> {
  if (!getConn().scfUrl.trim() || !getConn().apiKey.trim()) {
    state.downloadResult = '未配置 SCF 端点，请先到设置页填写'
    return
  }
  state.downloading = true
  state.downloadResult = null
  try {
    const result = await invoke<DownloadMissingResult>('download_missing_reports', {
      state: state.state,
      scfUrl: getConn().scfUrl,
      apiKey: getConn().apiKey,
      gameId: getConn().gameId || null,
    })
    const parts = [`新下载 ${result.downloaded} 条`, `已有 ${result.skipped} 条`]
    if (result.failed.length > 0) parts.push(`失败 ${result.failed.length} 条`)
    state.downloadResult = parts.join('，')
    // 下载完成后刷新列表与计数（新日志可分析了，列表数据也更新了）
    await Promise.all([loadIssues(), refreshCounts()])
  } catch (e) {
    state.downloadResult = `下载失败: ${typeof e === 'string' ? e : String(e)}`
  } finally {
    state.downloading = false
  }
}

export function useIssues() {
  return {
    state: readonly(state),
    loadIssues,
    switchState,
    loadMore,
    actOnIssue,
    clearActionError,
    refreshCounts,
    downloadMissing,
  }
}
