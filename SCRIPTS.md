# Panel 应用构建和运行脚本

## 📋 概述

本项目**仅支持 Panel 应用**,不再支持 Panel 相关的构建和运行。

## 🚀 运行应用

### 开发模式运行

```bash
# 默认运行 Panel 应用
./script/run

# 带参数运行
./script/run -- --no-gpu

# Release 模式
./script/run --release

# 指定 profile
./script/run --profile release-lto
```

### 说明

- ✅ 默认编译并运行 `panel` 应用
- ✅ 使用 `oss` 渠道配置
- ✅ macOS 上会生成 `.app` 包并自动打开
- ❌ 不再支持 `panel` 或 `panel-local`

## 📦 打包应用

### 创建 DMG 安装包

```bash
# 默认打包 (Release 模式, Universal Binary)
./script/macos/bundle

# Debug 模式
./script/macos/bundle --debug

# 跳过构建(使用已有二进制)
./script/macos/bundle --skip-build

# 打包后打开
./script/macos/bundle -o

# 自签名
./script/macos/bundle --selfsign

# 指定架构
./script/macos/bundle --arch aarch64
./script/macos/bundle --arch x86_64
```

### 输出位置

打包完成后,DMG 文件位于:
```
target/{arch}/{profile}/bundle/osx/dmg/panel/Panel.dmg
```

例如:
- `target/aarch64-apple-darwin/release-lto/bundle/osx/dmg/panel/Panel.dmg`
- `target/x86_64-apple-darwin/release-lto/bundle/osx/dmg/panel/Panel.dmg`

## 🎨 图标处理

### 同步所有渠道图标

图标**不生成、不处理**：像素一律直接来自 panel-bk 的产物（口径见
`app/channels/panel/icon/README.md`）。`panel` 渠道是 canonical 真源，
脚本只做逐字节同步：

```bash
# 把 app/channels/panel/icon/no-padding/ 同步到其余 5 个渠道
python3 script/generate_icons.py

# 只校验（漂移 / 缺文件 / icon.ico 条目数不足即非零退出）
python3 script/generate_icons.py --verify
```

### 图标源文件

- **canonical**: `app/channels/panel/icon/no-padding/`（来源 rakazo → panel-bk，Apache-2.0）
- **同步目标**: `app/channels/{channel}/icon/no-padding/`
- **尺寸档**: 16x16, 32x32, 48x48, 64x64, 128x128, 256x256, 512x512；
  `icon.ico` 内为 16/24/32/48/64/128/256 七条 PNG
- **macOS**: `Panel.icns`（iconutil 直出）由 `compile_icon` 逐字节拷成 bundle 的 `AppIcon.icns`。
  **不走 actool / `Assets.car`** —— actool 会把浅色底板烤进产物（实测浅底板 13.47% vs
  iconutil 直出 0.00%），那圈底板就是"白边"；代价是放弃 macOS 26 icon tinting。

## ⚙️ 配置说明

### Cargo.toml 配置

Panel 应用的打包配置在 `app/Cargo.toml`:

```toml
[package.metadata.bundle.bin.panel]
category = "public.app-category.developer-tools"
copyright = "© 2025, Denver Technologies, Inc"
identifier = "dev.panel.Panel"
name = "Panel"
icon = ["channels/panel/icon/no-padding/512x512.png", "channels/panel/icon/no-padding/icon.ico"]
```

### 环境变量

运行脚本使用的环境变量:

- `PANEL_BIN_NAME` - 固定为 `panel`
- `PANEL_CHANNEL` - 固定为 `oss`
- `FEATURES` - cargo 特性,默认为 `gui`

## 📝 重要说明

1. **仅支持 Panel**: 所有脚本已移除对旧应用名的支持
2. **图标处理**: 不生成、不处理，像素直接取自 panel-bk 产物；canonical 目录见
   `app/channels/panel/icon/README.md`
3. **打包输出**: DMG 名称固定为 `Panel.dmg`
4. **应用标识**: `dev.panel.Panel`（全量改名已覆盖标识符层与持久化层）
5. **URL Scheme**: `panel://`（同上）

## 🔧 故障排查

### 编译错误

```bash
# 清理后重新编译
cargo clean
./script/run
```

### 图标未更新

```bash
# 从 canonical 同步图标到各渠道（纯字节拷贝）
python3 script/generate_icons.py

# 清理缓存后打包
rm -rf target/*/bundle/osx/Panel.app
./script/macos/bundle
```

### 运行问题

```bash
# 查看详细日志
./script/run -- --log-level debug

# 查看日志文件
tail -f /tmp/panel-*.log
```

## 📚 相关脚本

- `script/run` - 跨平台运行入口
- `script/macos/run` - macOS 专用运行脚本
- `script/macos/bundle` - macOS 打包脚本
- `script/generate_icons.py` - 渠道图标同步 / 校验（不做图像处理）
- `script/compile_icon` - 把 canonical `Panel.icns` 逐字节装进 .app 并做产物级硬验收（不走 actool）
