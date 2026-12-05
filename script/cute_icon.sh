#!/bin/bash
#
# Panel 应用图标的唯一来源配置。
# 所有 run / bundle 脚本在打包前必须 source 本文件并调用 verify_cute_icon_assets。
#
# 图标资源：
#   - cargo bundle: app/channels/cute/icon/no-padding/
#   - macOS 自适应图标: app/channels/cute/icon/AppIcon.icon (由 compile_icon 编译)
#
# 像素一律直接取自 panel-bk 的产物：不白边、不重采样、不做任何图像处理。
# 来源与授权见 app/channels/cute/icon/README.md；各渠道一致性由
# `python3 script/generate_icons.py --verify` 把关。

: "${REPO_ROOT:?REPO_ROOT must be set before sourcing script/cute_icon.sh}"

CUTE_ICON_CHANNEL="cute"
CUTE_ICON_VARIANT="no-padding"
CUTE_ICON_BASE="${REPO_ROOT}/app/channels/${CUTE_ICON_CHANNEL}/icon"
CUTE_ICON_ASSET_DIR="${CUTE_ICON_BASE}/${CUTE_ICON_VARIANT}"
CUTE_ICON_APPICON_BUNDLE="${CUTE_ICON_BASE}/AppIcon.icon"

export CUTE_ICON_CHANNEL CUTE_ICON_VARIANT

verify_cute_icon_assets() {
    local missing=0

    for path in \
        "${CUTE_ICON_ASSET_DIR}/512x512.png" \
        "${CUTE_ICON_ASSET_DIR}/icon.ico"; do
        if [[ ! -f "$path" ]]; then
            echo "error: missing Panel icon asset: $path" >&2
            missing=1
        fi
    done

    if [[ ! -d "$CUTE_ICON_APPICON_BUNDLE" ]]; then
        echo "error: missing Cute AppIcon.icon bundle: $CUTE_ICON_APPICON_BUNDLE" >&2
        missing=1
    fi

    if [[ "$missing" -ne 0 ]]; then
        echo "hint: canonical 资产在 app/channels/cute/icon/no-padding/（直接取 panel-bk 产物，不处理）" >&2
        echo "      同步到各渠道：python3 script/generate_icons.py" >&2
        return 1
    fi

    return 0
}

# 将 Panel 官方图标写入 .app bundle（macOS）。
# 编译后做产物级验收：app 里必须存在新图标产物且 Info.plist 指向它，
# 否则返回失败——调用方（bundle/run 脚本）在 set -e 下会中止打包，
# 杜绝「带着错误图标静默发布」。
apply_cute_app_icon() {
    local app_bundle_path="$1"
    if [[ -z "$app_bundle_path" ]]; then
        echo "error: apply_cute_app_icon requires an .app bundle path" >&2
        return 1
    fi

    verify_cute_icon_assets || return 1
    "${REPO_ROOT}/script/compile_icon" "$CUTE_ICON_CHANNEL" "$app_bundle_path" || return 1

    # 产物验收：Assets.car（自适应图标）或 AppIcon.icns（旧式回退）至少
    # 存在一个，且 Info.plist 已指向 AppIcon。
    local resources_dir="$app_bundle_path/Contents/Resources"
    local info_plist="$app_bundle_path/Contents/Info.plist"
    if [[ ! -f "$resources_dir/Assets.car" && ! -f "$resources_dir/AppIcon.icns" ]]; then
        echo "error: apply_cute_app_icon: no icon artifact (Assets.car/AppIcon.icns) in $resources_dir" >&2
        return 1
    fi
    local icon_file
    icon_file=$(plutil -extract CFBundleIconFile raw "$info_plist" 2>/dev/null || echo "")
    if [[ "$icon_file" != "AppIcon" ]]; then
        echo "error: apply_cute_app_icon: Info.plist still references '$icon_file' instead of AppIcon" >&2
        return 1
    fi
}

# Linux / Windows 打包使用的 PNG/ICO 目录（panel-bk 原样产物，无白边）。
cute_icon_asset_dir_for_channel() {
    local channel="${1:-$CUTE_ICON_CHANNEL}"
    local variant_dir="${REPO_ROOT}/app/channels/${channel}/icon/${CUTE_ICON_VARIANT}"
    if [[ -d "$variant_dir" && -f "${variant_dir}/512x512.png" ]]; then
        echo "$variant_dir"
        return 0
    fi
    echo "${REPO_ROOT}/app/channels/${channel}/icon/no-padding"
}
