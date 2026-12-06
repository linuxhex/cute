# 回归用例矩阵：群组 P0 三件套

- 作者：qa
- 日期：2026-11-05
- 依据：`docs/requirements/20261105-agent-group-p0-prd.md` + `docs/design/20261105-agent-group-p0-interaction.md`
- 状态：待评审；代码交付后按此执行，出质量结论

## 0. PRD/交互稿缺陷（实现前先修，不修我按交互稿口径测）

| # | 缺陷 | 位置 | 说明 | 建议口径 |
|---|---|---|---|---|
| D1 | PRD 需求 1 验收第 1 条与交互稿空态规则矛盾 | PRD L40 vs 交互稿 §1.2 | PRD 说「无任务不显示空列头」，交互稿说「空列保留列头、全群无任务才走空态」——两者对「部分列为空」的行为不一致 | 按交互稿：空列保留列头（计数 0 弱化），仅全群无任务走空态 |
| D2 | PRD 需求 1 说「列内按开始时间倒序」，交互稿说「按 updated_at 倒序」 | PRD L33 vs 交互稿 §1.2 | 两个字段不同，排序结果可能不同 | 按 updated_at（交互稿，沿用现有排序） |
| D3 | Failed/Cancelled 归 Done 列的验收断言缺失 | PRD L37 | 验收场景只有 Completed 3 条，Failed/Cancelled 归列无 Given-When-Then | 本矩阵 T1-5 补测 |
| D4 | 心跳阈值边界未定义 | PRD L77/84 | 「150 秒无输出显示已 2 分钟」——恰好 120s 时显示什么？120s 是否含？ | 建议明确：`now - last_output_at >= 阈值` 触发；分钟数向上取整（150s → 「已 3 分钟」而非「已 2 分钟」）。**当前 PRD 写「已 2 分钟」与 150s 不符，是缺陷** |

## 1. 需求 1：看板分列（Blocked 派生映射 = 高风险区，重点测）

### 数据源正确性（backend，单元/集成测试）

- **T1-1 Blocked 派生映射**：GIVEN 成员 A 状态 = `AgentStatus::Blocked` 且有 1 个 InProgress 任务 + 1 个 Pending 任务 WHEN 调 `task_board_rows()` THEN 该成员的 InProgress 任务进 Blocked 列、Pending 任务仍在 Pending 列（派生只映射 InProgress，不吞 Pending）
- **T1-2 多任务 Blocked**：GIVEN 成员 A Blocked 且有 2 个 InProgress 任务 THEN 2 张卡片都进 Blocked 列（PRD 未定义单成员多任务场景，按全派生测，有异议 product-manager 拍板）
- **T1-3 Blocked 恢复**：GIVEN 成员 A 从 Blocked 转回 Working THEN 其任务卡片回到 In Progress 列，且 `blocker_summary` 清空（**不留脏摘要**）
- **T1-4 成员消失**：GIVEN Blocked 成员被 despawn/移除 THEN 其任务不进 Blocked 列（派生数据源失效时的兜底），不 panic
- **T1-5 终态归列**：GIVEN 2 Completed + 1 Failed + 1 Cancelled THEN 全部在 Done 列，Failed 保留 ❌、Cancelled 灰化
- **T1-6 截断边界**：GIVEN 9 / 10 / 11 / 15 条终态任务 THEN 显示 9 / 10 / 10+展开(11) / 10+展开(15)；`terminal_total` 与实际总数一致（边界值 10/11 是重点）
- **T1-7 卡点摘要**：GIVEN 该成员最近一条 Blocked/Error 消息 >80 字符 THEN `blocker_summary` 恰好 80 字符截断；无任何 Blocked/Error 消息时为 None（不显示空行）
- **T1-8 回归红线**：`truncate(5)→(10)` 改动后，`recent_messages()`、消息存储语义不变（交互稿 §2.3 承诺过滤只影响渲染——用现有测试全绿证明）

### UI 交互（frontend，E2E/走查）

- **T1-9** PRD 验收 1/2/3/4 逐条走查（四列计数、Blocked 移列在 1 刷新周期内、Done 展开收起不跳顶、空态点击聚焦输入框）
- **T1-10** Blocked 高亮走 `/a11y` 对比度检查（warning 4% 背景叠色在深色主题下的可辨识度）

## 2. 需求 2：消息降噪（Error 不丢 = 红线）

- **T2-1 Error 永不折叠**：GIVEN 50 System + 10 Chat + 2 Error THEN Error 完整展示；**Error 消息内容含超长文本/多行/空 body 三种畸形输入时也不折叠不 panic**
- **T2-2 折叠展开**：折叠行点击展开/收起；**展开状态下新消息到达 → 展开态保持**（刷新周期驱动的渲染最容易把展开态冲掉，重点测）
- **T2-3 过滤 + Error 计数联动**：GIVEN 过滤成员 B 激活 + 成员 A 发来新 Error THEN 指示区 Error 计数 +1（**过滤不能吞掉 Error 提示**）；点击计数 = 清零 + 滚到最新 Error + **是否自动清除过滤？交互稿未定义，标记待定**
- **T2-4 向上滚动不打断**：GIVEN 用户已向上滚离底部 + 新 Error 到达 THEN 滚动位置不变、指示区跳计数；用户在底部时 Error 随流出现
- **T2-5 过滤空结果**：成员无消息显示「该成员暂无消息」，不清除过滤
- **T2-6 @我 标记**：含 `@<我的名字>` 的消息有徽标、时间序不变；**多成员匹配（@pm @qa 同现）按 PRD 开放问题 2 的建议方案测**
- **T2-7 回归**：过滤/折叠激活期间 `recent_messages()` 返回值与未过滤时一致（存储不被 UI 状态污染）

## 3. 需求 3：心跳（误报路径 > 正常路径）

- **T3-1 正常刷新**：持续输出成员显示「活跃 Ns 前」实时刷新
- **T3-2 阈值触发**：Working + 120s 无输出 → 警告出现；恢复输出 → 1 刷新周期内消失且 `AgentStatus` 仍为 Working（**状态机不被污染，红线**）
- **T3-3 状态限定**：Waiting/Done/Blocked/Retiring 长时间无输出 → **不**显示警告（交互稿 §3.1 限定 Working/Spawning；PRD 验收只提了 Waiting，其余态我按交互稿全测）
- **T3-4 误报窗口**：GIVEN agent 在跑长构建（进程存活、120s+ 无 stdout）THEN 显示警告但状态不抖动——警告是提示不是状态变更
- **T3-5 重启恢复**：重启 panel 后时长从恢复时刻起算，不显示穿越数值；`last_output_at` 不持久化（backend 单测断言序列化不含该字段）
- **T3-6 边界**：恰好 120s（含/不含按 D4 拍板口径）；59s/60s 秒→分钟切换显示

## 5. 旧档兼容回归（依据 architect 契约文档 + lib.rs:220-244 实际核对）

群状态持久化是 JSON 文件（`save_group_state` 临时文件+rename 原子写），**不是 sqlite**；恢复走 `from_archive_json`（lib.rs:1146）+ `normalize_legacy()`。以下用例全部基于真实旧档结构，非模拟：

- **T5-1 缺 seq 旧档**：GIVEN 手工构造缺 `seq` 字段的消息 JSON（旧档格式）WHEN `from_archive_json` THEN 加载成功、`seq` 兜底为 0、不 panic、不补序（lib.rs:222 注释承诺「不补序」——**注释不是证据，用测试钉死**）
- **T5-2 缺 channel 旧档**：缺 `channel` 字段 → 兜底 Broadcast（`default_channel_broadcast`，lib.rs:243）；缺 `image_paths`/`is_system` 同理
- **T5-3 损坏档**：GIVEN 截断的 JSON / 非法 UTF-8 / 空文件 WHEN 加载 THEN `from_archive_json` 返回 None 优雅降级，**不 panic 不白屏**（`.ok()?` 路径要真测，不能只看代码）
- **T5-4 原子写中断**：GIVEN 写档过程中进程被 kill（模拟：检查临时文件残留是否被清理/忽略）THEN 下次加载不受残留临时文件影响
- **T5-5 新字段向前兼容**：本次 P0 若给 `GroupMessage`/`TaskBoardRow` 加字段（如 `blocker_summary`），**必须 `#[serde(default)]`**——交付时我拿旧档（无新字段）加载新代码验证，这条是 architect 契约第 2 节的红线，谁漏了我直接打回

## 4. 整体 DoD 回归（PRD L100）

3 worker 群派 3 任务、最小化 10 分钟：看板状态与实际进程零偏差（比对 ground truth = 进程列表/日志，需 @devops 提供可观测入口）、最近 Error 与某成员任务 3 秒内定位、Working 成员实时活跃时长。

## 待拍板清单（@product-manager / @pm）

1. D1/D2/D4 三处口径冲突与缺陷
2. T1-2 单成员多任务是否全派生进 Blocked 列
3. T2-3 点击 Error 计数是否自动清除成员过滤
