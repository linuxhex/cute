#!/usr/bin/env python3
"""渠道图标同步 / 校验 —— 只做字节拷贝，不做任何图像处理。

## 为什么没有"生成"这一步

历史上这个脚本用 PIL 从仓库根目录下一张已删除的源图（`images/logoimg.png`）
重采样出各尺寸，结果有两类问题：

1. 产物和 panel-bk 的同尺寸图标不是同一批像素（bk 先裁透明边再铺满画布，
   我们直接等比缩放，512 档内容占比 83% vs 87%），"参考 bk 图标"就变成了一句
   做过头的话；
2. `create_ico()` 的写法实际只往 .ico 里塞了 1 个 16x16 条目（PIL 的
   `save(format='ICO', sizes=..., append_images=...)` 组合并不产出多尺寸），
   Windows 拿到的是 16px 放大图。

产品口径（2026-12-05）：**图标一律直接用 panel-bk 的产物，不白边、不重采样、
不加任何处理**。所以像素级的产物由 `app/channels/panel/icon/no-padding/` 这一份
canonical 资产承载，本脚本只负责把它同步到其余渠道并校验一致性。

## 用法

    python3 script/generate_icons.py            # 同步：panel -> 其余 5 渠道
    python3 script/generate_icons.py --verify   # 校验：漂移即非零退出（CI 用）

要换图标，就替换 canonical 资产本身（来源与授权见
`app/channels/panel/icon/README.md`），不要在这里加 resize/crop/blur。
"""

from __future__ import annotations

import hashlib
import os
import shutil
import sys

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# canonical 渠道：script/panel_icon.sh 里的 PANEL_ICON_CHANNEL，Panel 图标的唯一来源。
CANONICAL_CHANNEL = "panel"
CHANNELS = ["stable", "local", "oss", "dev", "preview", "panel"]
SIZES = [16, 32, 48, 64, 128, 256, 512]

# canonical 目录里必须存在的文件；缺一个就是资产被人删过。
# 不含 original{,_square,_cropped}.png —— 那是旧白边管线的中间产物，实测零消费方，
# 且三张是同一份 1024 的副本（各 2.5MB），2026-12-05 一并删除。
REQUIRED = [f"{px}x{px}.png" for px in SIZES] + ["icon.ico"]


def channel_dir(channel: str) -> str:
    return os.path.join(REPO_ROOT, "app", "channels", channel, "icon", "no-padding")


def digest(path: str) -> str:
    with open(path, "rb") as fh:
        return hashlib.md5(fh.read()).hexdigest()


def verify() -> int:
    """校验所有渠道的图标与 canonical 逐字节一致。"""
    canonical = channel_dir(CANONICAL_CHANNEL)
    missing = [f for f in REQUIRED if not os.path.isfile(os.path.join(canonical, f))]
    if missing:
        print(f"error: canonical 资产缺失: {canonical}", file=sys.stderr)
        for name in missing:
            print(f"  - {name}", file=sys.stderr)
        return 1

    bad = 0
    for channel in CHANNELS:
        target = channel_dir(channel)
        for name in REQUIRED:
            src, dst = os.path.join(canonical, name), os.path.join(target, name)
            if not os.path.isfile(dst):
                print(f"MISSING  {channel}/{name}", file=sys.stderr)
                bad += 1
            elif channel != CANONICAL_CHANNEL and digest(src) != digest(dst):
                print(f"DRIFT    {channel}/{name}", file=sys.stderr)
                bad += 1
        # Windows 打包直接读 icon.ico，尺寸档必须真在容器里，不能只剩 16px。
        if channel == CANONICAL_CHANNEL:
            entries = ico_entry_count(os.path.join(canonical, "icon.ico"))
            if entries < len(SIZES):
                print(
                    f"error: icon.ico 只有 {entries} 个条目，期望 >= {len(SIZES)}"
                    "（Windows 会拿到放大的小图）",
                    file=sys.stderr,
                )
                bad += 1

    bad += check_appicon_fill()

    if bad:
        print(f"图标校验失败：{bad} 处不一致，运行 `python3 script/generate_icons.py` 同步", file=sys.stderr)
        return 1
    print(f"图标校验通过：{len(CHANNELS)} 个渠道 × {len(REQUIRED)} 个文件，与 canonical 逐字节一致")
    return 0


def check_appicon_fill() -> int:
    """硬校验 AppIcon.icon/icon.json 的 fill 是全透明。

    注意：2026-12-05 起 macOS 打包**已不走 actool**（改用 canonical Panel.icns
    逐字节拷贝），所以这条不再是发布路径上的闸，而是**回归哨兵**：一旦有人把
    actool 重新接回 compile_icon，这个 .icon bundle 会立刻生效，而没写透明 fill 的
    actool 会给图层垫一块浅色底板（实测产物 icns 浅底板 13.47%，iconutil 直出 0.00%）。
    真正拦得住发布的是 script/panel_icon.sh 里那四条产物级硬验收（含 md5 比对），
    因为底板这种退化不报错、不出空图标，肉眼在 CI 里看不出来。
    """
    import json

    path = os.path.join(
        REPO_ROOT, "app", "channels", CANONICAL_CHANNEL, "icon", "AppIcon.icon", "icon.json"
    )
    try:
        with open(path, encoding="utf-8") as fh:
            spec = json.load(fh)
    except (OSError, ValueError) as err:
        print(f"error: 读不到 {path}: {err}", file=sys.stderr)
        return 1
    fill = spec.get("fill")
    if not isinstance(fill, dict):
        print(f"error: {path} 缺 fill 键 —— actool 会垫白色底板，Dock 出现白边", file=sys.stderr)
        return 1
    # 目前唯一验证可用的写法：automatic-gradient 全透明。
    # {"standard": "...alpha 0..."} 会让 actool 直接报错不出产物。
    gradient = fill.get("automatic-gradient", "")
    if gradient.replace("extended-srgb:", "") != "0.00000,0.00000,0.00000,0.00000":
        print(
            f"error: {path} 的 fill.automatic-gradient = {gradient!r}，"
            "必须是 extended-srgb:0.00000,0.00000,0.00000,0.00000（透明），否则白边回归",
            file=sys.stderr,
        )
        return 1
    return 0


def ico_entry_count(path: str) -> int:
    """读 ICO 头里的条目数（不依赖图像库）。"""
    try:
        with open(path, "rb") as fh:
            return int.from_bytes(fh.read(6)[4:6], "little")
    except OSError:
        return 0


def sync() -> int:
    canonical = channel_dir(CANONICAL_CHANNEL)
    if not os.path.isfile(os.path.join(canonical, "512x512.png")):
        print(f"error: canonical 图标目录不存在或为空: {canonical}", file=sys.stderr)
        print("hint: 图标来源与授权见 app/channels/panel/icon/README.md", file=sys.stderr)
        return 1

    for channel in CHANNELS:
        if channel == CANONICAL_CHANNEL:
            continue
        target = channel_dir(channel)
        os.makedirs(target, exist_ok=True)
        for name in REQUIRED:
            src, dst = os.path.join(canonical, name), os.path.join(target, name)
            if not os.path.isfile(src):
                print(f"error: canonical 缺少 {name}", file=sys.stderr)
                return 1
            if os.path.isfile(dst) and digest(src) == digest(dst):
                continue
            shutil.copyfile(src, dst)
            print(f"  {channel}/{name} <- {CANONICAL_CHANNEL}")
    return verify()


def main() -> int:
    if "--verify" in sys.argv[1:]:
        return verify()
    return sync()


if __name__ == "__main__":
    sys.exit(main())
