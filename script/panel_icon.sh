#!/bin/bash
#
# Panel 应用图标的唯一来源配置。
# 所有 run / bundle 脚本在打包前必须 source 本文件并调用 verify_panel_icon_assets。
#
# 图标资源：
#   - cargo bundle: app/channels/panel/icon/no-padding/
#   - macOS .app 图标: app/channels/panel/icon/Panel.icns（compile_icon 逐字节拷成 AppIcon.icns）
#
# macOS 侧**不再用 actool 编 AppIcon.icon**：actool 会把浅色底板烤进产物 icns
# （实测浅底板 13.47%，而 iconutil 直出的 Panel.icns 是 0.00%），那圈底板就是用户
# 说的"白边"。AppIcon.icon 目录保留，只作为 1024 母图（Assets/4-2.png）的存放处。
# 代价：放弃 macOS 26 icon tinting / 自适应样式。
#
# 像素一律直接取自 panel-bk 的产物：不白边、不重采样、不做任何图像处理。
# 来源与授权见 app/channels/panel/icon/README.md；各渠道一致性由
# `python3 script/generate_icons.py --verify` 把关。

: "${REPO_ROOT:?REPO_ROOT must be set before sourcing script/panel_icon.sh}"

PANEL_ICON_CHANNEL="panel"
PANEL_ICON_VARIANT="no-padding"
PANEL_ICON_BASE="${REPO_ROOT}/app/channels/${PANEL_ICON_CHANNEL}/icon"
PANEL_ICON_ASSET_DIR="${PANEL_ICON_BASE}/${PANEL_ICON_VARIANT}"
PANEL_ICON_APPICON_BUNDLE="${PANEL_ICON_BASE}/AppIcon.icon"
PANEL_ICON_MAC_ICNS="${PANEL_ICON_BASE}/Panel.icns"

export PANEL_ICON_CHANNEL PANEL_ICON_VARIANT

verify_panel_icon_assets() {
    local missing=0

    for path in \
        "${PANEL_ICON_ASSET_DIR}/512x512.png" \
        "${PANEL_ICON_ASSET_DIR}/icon.ico"; do
        if [[ ! -f "$path" ]]; then
            echo "error: missing Panel icon asset: $path" >&2
            missing=1
        fi
    done

    # macOS 打包真需的是这份 icns（compile_icon 逐字节拷进 bundle）；
    # AppIcon.icon 不再是打包输入，所以不检查它，改检查实际会被拷的文件。
    if [[ ! -f "$PANEL_ICON_MAC_ICNS" ]]; then
        echo "error: missing Panel macOS icon source: $PANEL_ICON_MAC_ICNS" >&2
        missing=1
    fi

    if [[ "$missing" -ne 0 ]]; then
        echo "hint: canonical 资产在 app/channels/panel/icon/no-padding/（直接取 panel-bk 产物，不处理）" >&2
        echo "      同步到各渠道：python3 script/generate_icons.py" >&2
        return 1
    fi

    return 0
}

# 将 Panel 官方图标写入 .app bundle（macOS）。
# 编译后做产物级验收：app 里必须存在新图标产物且 Info.plist 指向它，
# 否则返回失败——调用方（bundle/run 脚本）在 set -e 下会中止打包，
# 杜绝「带着错误图标静默发布」。
apply_panel_app_icon() {
    local app_bundle_path="$1"
    if [[ -z "$app_bundle_path" ]]; then
        echo "error: apply_panel_app_icon requires an .app bundle path" >&2
        return 1
    fi

    verify_panel_icon_assets || return 1
    "${REPO_ROOT}/script/compile_icon" "$PANEL_ICON_CHANNEL" "$app_bundle_path" || return 1

    # 产物验收。四条都是硬失败，因为图标退化成"带浅底板"是不报错、不空图标、
    # 只有肉眼能看出来的那种缺陷（本轮已经错过一次：只看 PNG 字节就误报"无白边"）。
    local resources_dir="$app_bundle_path/Contents/Resources"
    local info_plist="$app_bundle_path/Contents/Info.plist"

    if [[ ! -f "$resources_dir/AppIcon.icns" ]]; then
        echo "error: apply_panel_app_icon: AppIcon.icns 不在 $resources_dir" >&2
        return 1
    fi

    # 必须与 canonical Panel.icns 逐字节相同。这一条专门拦 actool：它生成的同名文件
    # 尺寸/内容都不同（256 档、浅底板 13.47%），md5 一比就露。
    local src_md5 dst_md5
    src_md5=$(md5 -q "$PANEL_ICON_MAC_ICNS")
    dst_md5=$(md5 -q "$resources_dir/AppIcon.icns")
    if [[ "$src_md5" != "$dst_md5" ]]; then
        echo "error: apply_panel_app_icon: AppIcon.icns 与 canonical Panel.icns 不一致" >&2
        echo "  canonical=$src_md5 bundle=$dst_md5（疑似 actool 产物混入）" >&2
        return 1
    fi

    # Assets.car 存在 => 系统优先取自适应图标，会把干净 icns 盖掉。
    if [[ -f "$resources_dir/Assets.car" ]]; then
        echo "error: apply_panel_app_icon: Assets.car 仍存在，系统会优先取它（带浅底板那套）" >&2
        return 1
    fi

    local icon_file
    icon_file=$(plutil -extract CFBundleIconFile raw "$info_plist" 2>/dev/null || echo "")
    if [[ "$icon_file" != "AppIcon" ]]; then
        echo "error: apply_panel_app_icon: Info.plist still references '$icon_file' instead of AppIcon" >&2
        return 1
    fi

    # CFBundleIconName 会把查找指向 Assets.car；car 已删，留着这个键就是半套配置。
    if plutil -extract CFBundleIconName raw "$info_plist" >/dev/null 2>&1; then
        echo "error: apply_panel_app_icon: CFBundleIconName 仍在 plist 里，会让系统去找已删除的 Assets.car" >&2
        return 1
    fi
}

# Linux / Windows 打包使用的 PNG/ICO 目录（panel-bk 原样产物，无白边）。
panel_icon_asset_dir_for_channel() {
    local channel="${1:-$PANEL_ICON_CHANNEL}"
    local variant_dir="${REPO_ROOT}/app/channels/${channel}/icon/${PANEL_ICON_VARIANT}"
    if [[ -d "$variant_dir" && -f "${variant_dir}/512x512.png" ]]; then
        echo "$variant_dir"
        return 0
    fi
    echo "${REPO_ROOT}/app/channels/${channel}/icon/no-padding"
}
