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
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import png_identity as pi  # noqa: E402  纯标准库同源判据（轮廓 IoU + 主色相）

# canonical 渠道：script/panel_icon.sh 里的 PANEL_ICON_CHANNEL，Panel 图标的唯一来源。
CANONICAL_CHANNEL = "panel"
CHANNELS = ["stable", "local", "oss", "dev", "preview", "panel"]
SIZES = [16, 32, 48, 64, 128, 256, 512]

# 应用图标母图（1024，带 alpha）：Dock 图标与左栏头像都必须由它派生。
APPICON_PNG = os.path.join(REPO_ROOT, "app", "assets", "bundled", "png", "appicon.png")
ACTOOL_MASTER_PNG = os.path.join(
    REPO_ROOT, "app", "channels", "panel", "icon", "AppIcon.icon", "Assets", "4-2.png"
)
MAC_ICNS = os.path.join(REPO_ROOT, "app", "channels", "panel", "icon", "Panel.icns")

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
    bad += check_mac_icns()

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


def check_mac_icns() -> int:
    """硬校验 macOS 打包真正用的 `Panel.icns` 与 canonical 应用图标是**同一张图**。

    这条闸是 2026-12-08 补的，因为它拦的那类缺陷当时**四处验收全绿**：
    本分支的 `Panel.icns` 还是上一代旧图（实测 1024 档轮廓 IoU 只有 0.6207、
    整幅不透明、主色相落在青蓝，而 canonical 是橙色幽灵），可 `no-padding/` 七档
    早已同步成 panel-bk 产物。于是：

    - 本文件的渠道一致性校验只比 `no-padding/*` 与 `icon.ico`（`REQUIRED` 不含 icns）→ 绿；
    - `script/panel_icon.sh:85-91` 比的是「bundle 里的 AppIcon.icns == canonical Panel.icns」
      → canonical 本身就是旧的，当然相等 → 绿；
    - 结果 Dock 图标与头像/其他渠道不同源，而**没有任何一道闸报错**。

    判据用「轮廓同源」而不是「字节相同」：合法的 iconutil 重出允许重编码像素，
    但**换图**必然把轮廓打散，那才是要拦的东西。阈值 `IOU_MIN_SAME_ART` 的实测依据见
    `script/png_identity.py` 顶部（同源 0.9707 / 不同源 0.6207，空档 0.32）。
    """
    problems: list[str] = []

    for path, what in [(APPICON_PNG, "应用图标母图"), (MAC_ICNS, "macOS 打包用的 icns")]:
        if not os.path.isfile(path):
            problems.append(f"{what} 不存在: {path}")
    if problems:
        for line in problems:
            print(f"error: {line}", file=sys.stderr)
        return 1

    appicon = open(APPICON_PNG, "rb").read()

    # 同一张 1024 母图在两处存放（in-app 用 appicon.png、actool 目录用 4-2.png）；
    # 它们分叉过一次就意味着「Dock 与界面不同图」这种事能干出来，必须逐字节钉住。
    if os.path.isfile(ACTOOL_MASTER_PNG):
        if digest(ACTOOL_MASTER_PNG) != hashlib.md5(appicon).hexdigest():
            problems.append(
                "AppIcon.icon/Assets/4-2.png 与 app/assets/bundled/png/appicon.png 字节不一致"
                f"（{digest(ACTOOL_MASTER_PNG)} vs {hashlib.md5(appicon).hexdigest()}）"
                "——同一张母图存了两份不同的像素，头像与 Dock 必然分叉"
            )
    else:
        print(f"note: 未找到 {ACTOOL_MASTER_PNG}，跳过母图一致性对照")

    try:
        tag, body = pi.icns_largest_png(MAC_ICNS)
    except pi.PngError as err:
        problems.append(f"Panel.icns 读不出 PNG 档: {err}")
        tag, body = None, None

    if body is not None:
        w, h, _d, _c, _i = pi.ihdr(body)
        if (w, h) < (512, 512):
            problems.append(
                f"Panel.icns 最大 PNG 档是 {tag}（{w}x{h}），至少要有 1024 或 512 档，"
                "否则 macOS 会拿小图放大（Dock 发虚）"
            )
        ratio = pi.iou(pi.alpha_mask(appicon), pi.alpha_mask(body))
        if ratio < pi.IOU_MIN_SAME_ART:
            problems.append(
                f"Panel.icns 的 {tag} 档与 appicon.png 不是同一张图：轮廓 IoU={ratio:.4f}"
                f"（阈值 {pi.IOU_MIN_SAME_ART}；实测同源 0.97 / 换图 0.62）"
                "\n    正确做法：用 panel-bk 那款应用图标重出 Panel.icns"
                "（口径见 app/channels/panel/icon/README.md 与 script/panel_icon.sh 头注释），"
                "不要在本地重采样或加底板"
            )
        elif digest(MAC_ICNS) and hashlib.md5(body).hexdigest() != hashlib.md5(appicon).hexdigest():
            print(
                f"note: Panel.icns 的 {tag} 档轮廓同源但字节不同（合法重编码），"
                "如非有意请从 canonical 母图重出以保持逐字节可追"
            )

    if problems:
        for line in problems:
            print(f"error: {line}", file=sys.stderr)
        return len(problems)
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
