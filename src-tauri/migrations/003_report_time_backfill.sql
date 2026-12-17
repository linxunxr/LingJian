-- 上报时间回填。
-- v0.5.7 之前三条入库路径都把下载时刻写进了 report_time（与 downloaded_at 相同），
-- 界面与 MCP 却把它当上报时间展示。有关联 Issue 的记录改用 Issue 创建时间
-- （服务端时间，带时区）。
--
-- 只处理 report_time 与 downloaded_at 完全相同的行：回填后两者不再相等，重跑不会重复处理；
-- 新版写入的记录即使仍退回下载时刻，也能在对应的 Issue 进入缓存后被补上。
UPDATE reports
SET report_time = (
    SELECT i.created_at
    FROM issue_list i
    WHERE i.issue_number = reports.issue_number
)
WHERE report_time = downloaded_at
  AND EXISTS (SELECT 1 FROM issue_list i WHERE i.issue_number = reports.issue_number);
