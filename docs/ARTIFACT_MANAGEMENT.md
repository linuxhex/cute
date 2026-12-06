# panel 产物与缓存管理约定

> devops 第一波 #5 落地。解决本地产物失控（当前 `target/` 实测 121GB，debug 110G + release 11G）。

## 问题基线

- `target/` 实测 **121GB**，零清理机制。
  - `target/debug/deps` 76G（依赖中间产物，重编译即重建）
  - `target/debug/incremental` 31G（增量编译缓存，过期即无用）
  - `target/release/deps` 9.2G
  - `target/release/Panel.app` + `.dmg` ~200M（分发物，发布后应归档或删）
- `.gitignore` 只忽略 `/target`、`/app/target`，**没有任何清理策略**。
- `.git` 486M、`~/.cargo/registry` 1.6G——这两项不在本次治理范围（git 由仓库治理，registry 是共享缓存）。

## 产物目录约定

| 目录 | 用途 | 生命周期 | 谁负责 |
|---|---|---|---|
| `target/debug/` | 本地开发增量编译 | **易失**，随时可删 | 开发者 |
| `target/release/` | release 构建产物 | **易失**，发布产物除外 | 开发者 |
| `target/release/*.app` `*.dmg` | 分发物 | 发布上传 GCS 后归档或删 | CI + 开发者 |
| `target/release/{stable,dev,preview,panel}` | 通道二进制 | **易失**，由 build 重建 | 开发者 |
| `~/.cargo/registry/` | 共享依赖源码缓存 | 跨工程共享，**不在本地清理范围** | — |

### 不变量

1. **`target/` 永远不应被 commit**（已被 `.gitignore` 覆盖）。
2. **分发物（dmg/app）在 CI 上传 GCS + GitHub Release 后必须从 runner 清除**——`create_release.yml` 已在 job 末尾清理，本地脚本补齐。
3. **清理脚本必须可干跑（dry-run）**——默认只打印将删除什么，带 `--apply` 才真删。

## 清理机制：`script/clean_artifacts`

### 本地：开发者手动 / 定时

```
script/clean_artifacts              # 干跑：打印将释放多少空间
script/clean_artifacts --apply      # 实际删除
script/clean_artifacts --days 7     # 只清理 7 天未访问的 incremental（默认 3）
script/clean_artifacts --keep-release  # 保留 target/release（默认会清 deps/incremental）
```

清理规则（保守，优先级从高到低）：

1. `target/debug/incremental/` — 增量缓存，删了最痛感最低（下次编译重建）。
2. `target/release/incremental/` — 同上。
3. 超过 `--days` 天未访问的 `target/{debug,release}/deps` 旧 `.rlib`/`.o`/`.d`。
4. `target/release/*.dmg`、`target/release/*.app` — 询问后删（分发物，上传 GCS 后无本地保留价值）。

**不碰**：`Cargo.lock`、`~/.cargo/registry`、`.git`、`target/` 以外的任何目录。

### CI：每次 job 末尾自清理

CI runner（尤其 GitHub-hosted）磁盘紧张会导致构建失败。`ci.yml` 的 tests job 已有部分清理，本次补强：

- 每个 release build job 结束后，若 `should_publish == true`，删除 `target/release/*.dmg`、`*.app`（已上传 GCS/GitHub）。
- self-hosted runner 定期跑 `script/clean_artifacts --apply --days 7`（cron，见下）。

## 验收

- [ ] `script/clean_artifacts` 干跑能正确报告 121GB 中可释放的部分。
- [ ] `--apply` 后 `target/debug/incremental` 清零，`cargo build` 仍成功（验证没删过头）。
- [ ] CI release job 末尾分发物被清除（runner 磁盘不再累积）。
