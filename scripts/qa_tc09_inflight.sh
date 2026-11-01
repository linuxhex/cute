#!/usr/bin/env bash
# TC-09：`@all` 时同时在飞的 claude 进程数 == max_inflight（默认 2，硬顶 5）。
#
# 两种互相独立的计量方式，建议同时用（黑盒为准，日志为交叉验证）：
#   sample : 运行期间每 200ms 采样 pgrep，取峰值。纯黑盒，不依赖日志。
#   log    : 扫 agent_group 日志，按 pid 做 +1/-1 前缀和，取峰值与终态存活数。
#
# 用法：
#   scripts/qa_tc09_inflight.sh sample [持续时间秒，默认 120]
#   scripts/qa_tc09_inflight.sh log <日志文件> [本次 run 起始行号]
#
# 日志口径（契约，字段名锁死）：
#   agent_spawn{member_id,pid,cwd,session_id,started_at,bypass,resume}   <- 真实 pid，spawn 成功后必打
#   agent_launch_intent{member_id,pid=-1,...}                            <- 仅意图，不计入在飞数
#   agent_exit{member_id,pid,exit_code,duration_ms,timed_out,truncated_stderr_bytes}
#   agent_group_bypass_enabled{group_id,user_confirm_ts,source}
#   agent_group_max_inflight_clamped{requested,applied,hard_cap}
#
# 注意：run 之间日志会累积，务必用「本次 run 起始行号」截断，避免历史 pid 计入峰值。

set -uo pipefail

# 只匹配本工程拉起的 claude CLI 主进程：claude -p --session-id <uuid> / --resume <uuid>
# 不匹配 claude 派生的 node/子命令（TC-09 只约束并发会话数）。
CLAUDE_PATTERN='claude -p --(session-id|resume)'

mode="${1:-}"

case "$mode" in
  sample)
    dur="${2:-120}"
    interval=0.2
    samples=$(( dur * 5 ))
    tmp="$(mktemp)"
    echo "采样 ${dur}s（每 ${interval}s 一次），模式: $CLAUDE_PATTERN"
    i=0
    while [ "$i" -lt "$samples" ]; do
      n=$(pgrep -f -- "$CLAUDE_PATTERN" 2>/dev/null | wc -l | tr -d ' ')
      echo "$n" >> "$tmp"
      i=$(( i + 1 ))
      sleep "$interval"
    done
    peak=$(sort -n "$tmp" | tail -1)
    echo "----"
    echo "peak_inflight=$peak"
    echo "分布: $(sort -n "$tmp" | uniq -c | tr '\n' ' ')"
    rm -f "$tmp"
    # PASS 判定由 qa 对照 max_inflight 手动确认（这里不猜配置值）：
    echo "判定：peak_inflight 必须 <= max_inflight（默认 2，硬顶 5）"
    ;;

  log)
    file="${2:-}"
    start="${3:-1}"
    if [ -z "$file" ] || [ ! -f "$file" ]; then
      echo "用法: $0 log <日志文件> [起始行号]" >&2
      exit 2
    fi
    # 按文件顺序即时间序做前缀和：spawn +1，exit -1；pid=-1 的占位/失败一律忽略。
    tail -n "+$start" "$file" | awk '
      /agent_spawn\{/ {
        if (match($0, /pid=[0-9]+/)) {
          pid = substr($0, RSTART + 4, RLENGTH - 4)
          if (pid + 0 > 0 && !(pid in live)) { live[pid] = 1; cur++; if (cur > peak) peak = cur }
        }
        next
      }
      /agent_exit\{/ {
        if (match($0, /pid=[0-9]+/)) {
          pid = substr($0, RSTART + 4, RLENGTH - 4)
          if (pid + 0 > 0 && (pid in live)) { delete live[pid]; cur-- }
        }
        next
      }
      END {
        printf "peak_inflight=%d\nalive_at_end=%d\n", peak + 0, cur + 0
        if (cur + 0 != 0) {
          printf "残留 pid:"
          for (p in live) printf " %s", p
          printf "\n"
        }
      }
    '
    echo "判定：peak_inflight <= max_inflight；alive_at_end 必须为 0（Stop/超时后无残留）"
    ;;

  *)
    echo "用法: $0 sample [秒] | $0 log <日志文件> [起始行号]" >&2
    exit 2
    ;;
esac
