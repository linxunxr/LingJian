# 灵鉴 (LingJian) - Claude Code 工作规范

## 项目简介
Path of Idle Immortals 日志分析工具 — 独立桌面应用（Tauri 2 + Vue 3 + Rust）。

## 沟通语言
请始终使用简体中文与我对话。

---

## 📝 Git 提交规范

### 小步提交原则
- **每次变更都必须使用 git 提交**
- **提交粒度**：一个语义一个提交
- **提交信息**：使用中文描述，简洁清晰

### 提交信息格式
```
<类型>: <描述>
```

**类型说明**：
- `feat:` 新功能、新内容
- `fix:` 修复 bug
- `refactor:` 代码重构（无功能变更）
- `style:` 代码格式、样式调整
- `docs:` 文档更新
- `perf:` 性能优化
- `chore:` 构建工具、依赖更新等杂项

---

## 技术栈

| 层 | 技术 |
|----|------|
| 桌面框架 | Tauri 2 |
| 前端 | Vue 3 + TypeScript + Vite |
| 后端 | Rust (reqwest, flate2, serde, rusqlite, regex) |
| 图表 | Chart.js |
| 主题 | 深色专业风格（Slate Dark + Blue） |

## 开发命令

```bash
npm run tauri dev    # 开发模式
npm run tauri build  # 构建发布
npm test             # 前端单元测试（vitest，含组件测试）
cargo test --lib     # Rust 后端单元测试（src-tauri/ 目录下）
```

## 注意事项

### 内容安全策略（CSP）
- `src-tauri/tauri.conf.json` 的 `app.security.csp` 禁止内联脚本与内联事件处理器。新增外部资源（字体、图片、接口域名）时必须在这里放行，否则生产包里会被静默拦截。
- **开发模式下 CSP 不生效**：`npm run tauri dev` 的页面由 Vite 提供，Tauri 没有注入点，`devCsp` 同样无效（所以没有配置）。CSP 相关的改动必须用生产构建验证：

```bash
npm run tauri build -- --no-bundle     # 只编译可执行文件：不打包，也不需要更新器签名密钥
src-tauri/target/release/lingjian.exe  # 直接运行即是生产模式
```

- 直接运行会读写本机正式的配置与数据目录；需要隔离时，用 `--config` 指向一份只含 `{"identifier": "com.lingjian.app.dev"}` 的 JSON 文件覆盖应用标识。
- 确认 CSP 没有误拦：启动前设置 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`，把四个页面都走一遍，在调试控制台里搜索 `Content Security Policy`，应当没有应用自身产生的报错。
