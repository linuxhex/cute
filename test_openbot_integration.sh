#!/bin/bash
# OpenBot集成测试脚本

echo "========================================="
echo "OpenBot Integration Test"
echo "========================================="
echo ""

# 检查feature是否启用
echo "1. Checking if 'openbot' feature is available..."
if grep -q "openbot" app/Cargo.toml; then
    echo "   ✅ openbot feature found in Cargo.toml"
else
    echo "   ❌ openbot feature NOT found in Cargo.toml"
    exit 1
fi

# 检查模块文件
echo ""
echo "2. Checking bot module files..."
files=(
    "app/src/bot/mod.rs"
    "app/src/bot/config.rs"
    "app/src/bot/models.rs"
    "app/src/bot/dispatcher.rs"
    "app/src/bot/handlers.rs"
    "app/src/bot/router.rs"
)

all_files_exist=true
for file in "${files[@]}"; do
    if [ -f "$file" ]; then
        echo "   ✅ $file exists"
    else
        echo "   ❌ $file NOT found"
        all_files_exist=false
    fi
done

if [ "$all_files_exist" = false ]; then
    exit 1
fi

# 检查UI组件
echo ""
echo "3. Checking UI integration..."
if [ -f "app/src/workspace/view/openbot_group_view.rs" ]; then
    echo "   ✅ OpenBot group view exists"
else
    echo "   ❌ OpenBot group view NOT found"
    exit 1
fi

# 检查lib.rs中的模块声明
echo ""
echo "4. Checking module registration in lib.rs..."
if grep -q "pub mod bot;" app/src/lib.rs; then
    echo "   ✅ bot module registered in lib.rs"
else
    echo "   ❌ bot module NOT registered in lib.rs"
    exit 1
fi

# 检查文档
echo ""
echo "5. Checking documentation..."
if [ -f "docs/openbot-integration.md" ]; then
    echo "   ✅ Integration documentation exists"
else
    echo "   ❌ Integration documentation NOT found"
fi

# 总结
echo ""
echo "========================================="
echo "Test Summary"
echo "========================================="
echo ""
echo "All core components are in place!"
echo ""
echo "Next steps:"
echo "1. Set environment variables:"
echo "   export TELEGRAM_BOT_TOKEN='your_token_here'"
echo ""
echo "2. Build with openbot feature:"
echo "   cargo build --features openbot"
echo ""
echo "3. Run the application:"
echo "   cargo run --bin dev --features openbot"
echo ""
echo "4. Check docs/openbot-integration.md for detailed usage"
echo ""
