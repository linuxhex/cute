#!/bin/bash
# 等待构建完成
while pgrep -f "cargo build --release" > /dev/null; do
    sleep 10
done
echo "✅ 构建完成"
tail -5 /private/tmp/claude-501/-Users-caomunian-Study-panel/c4248bc0-1d73-4e35-8d1d-ce5f7da7a9ff/tasks/bdbwdaa2i.output 2>/dev/null
