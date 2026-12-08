#!/usr/bin/env python3
"""角色/群头像资产（`seal-*.png`）的漂移哨兵 —— 只校验，不加工。

## 这些图是什么

左栏**角色头像**与**群拼脸每一格**用的都是「应用图标换色」：同一只幽灵穿不同工服，
和 Dock 里那个应用图标同一血统。口径来自用户三次同一句话：

- 2026-11-15「角色头像为什么不用给你的应用的图，改颜色呢，你自己做的不好看」
- 2026-11-20「群和 agent 角色的头像太丑了，不是给你应用图标了吗，照着应用图标一样换换颜色」
  （落进 panel-bk `src/app/agentAvatar.ts` 的注释）
- 2026-12-08「角色头像和群头像用应用图标，只是改不同颜色」

## 为什么必须逐字节等于 panel-bk 的产物

本仓 2026-12-05 起的图标口径是**直取 panel-bk 产物、不白边、不重采样、不加任何处理**
（见 `script/generate_icons.py` 头注释与 `app/channels/panel/icon/README.md`）。
头像同理：转色由 panel-bk 的 `scripts/gen-avatars.mjs` 完成（只转色相、保留每像素的
饱和度与明度，所以高光/暗部/投影一起走，不会变成没体积感的色块），我们不重做一遍。

实测教训：2026-11 我们自己生成过一批 `seal-*.png`，与 bk 的 `ghost-*.png` **8/8 字节不同**，
肉眼可见右下角残留白色弧边——这就是「之前是对的，后来不知为什么不对」的一半原因
（另一半是 2026-12-06 `b283da1c4` 把头像整条换成了厂商品牌 logo）。

来源（2026-12-08 同步）：`panel-bk/src/assets/avatars/ghost-<色>.png` →
`app/assets/bundled/png/seal-<色>.png`，色名一一对应、未改一个字节。

## 用法

    python3 script/verify_role_faces.py            # 校验，漂移即非零退出
    python3 script/verify_role_faces.py --list     # 打印期望清单（重新同步后更新本脚本用）

只依赖标准库：PNG 解码/轮廓/主色相走 `script/png_identity.py`（含 16-bit 母图），不引图像库。

## 除了字节，还锁「同源」

字节比对只拦「资产被重新处理过」。另一类缺陷是**头像与 Dock 图标根本不是同一张图**，
2026-12-08 实测到：`Panel.icns`（macOS 打包真正用的那份）在融合分支上还是上一代旧图，
而八张 seal 已是 panel-bk 幽灵 —— 轮廓 IoU 只有 0.6207（同源的实测值是 0.9707）。
所以这里额外钉三条**像素级**判据：

1. 每张 seal 的 alpha 轮廓必须与 `appicon.png` 同源（IoU ≥ `IOU_MIN_SAME_ART`）；
2. 八张的主色相两两至少差 `HUE_SEP_MIN_DEG`（撞色 = 所有角色同一张脸）；
3. `amber` 档应与母图同色相（bk `gen-avatars.mjs` 的 `HUES` 里 amber 是 delta=0 那档），
   其余七档必须偏离母图 —— 偏离 0 就说明转色那一步没生效。
"""

from __future__ import annotations

import hashlib
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import png_identity as pi  # noqa: E402

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FACE_DIR = os.path.join(REPO_ROOT, "app", "assets", "bundled", "png")
APPICON_PNG = os.path.join(FACE_DIR, "appicon.png")

# 八色 → 资产名。键是文件名里的色名，与 panel-bk `agentAvatar.ts` 的 GHOST_NAMES 同集合。
# 值是 2026-12-08 从 bk 产物同步后的 sha256；任何重采样/重压缩都会改变它。
EXPECTED = {
    "amber": "89a514a6555fb054081f8328a4282b89f3b77ab7c71f641d67ef5b539a14b016",
    "coral": "7a39277d284456282e66b8e4fecfee71ea150de1cad41a0493a7dd99a5483f25",
    "rose": "a4c19dcbe569f060d4df42a1afd7215a028102ac7bc614bbc30af25cfb28bec0",
    "violet": "2d0238b814befa8cc30f1bc2c154904f9ed89a8541165d0c7443e08f6b05dd9a",
    "azure": "60147b7dc1d734aaf328dffd03a16994c7238a5b9b68158e6ae4ca82c4ac6747",
    "teal": "828a9535de355b913033e4be0066741f1c4d60bbcd62e01e9714cf5ba1ddcde0",
    "lime": "95dec7723963385c7bdcbe5bb382613fdcc71ef5d2ed5362f8f6b0595f7f0a0a",
    "sand": "8759736efdffe7360577f873a0495712b3865371f5a776f9c28352c658093242",
}
SIDE_PX = 128  # bk 的 gen-avatars.mjs 用 sips 降到 128，与旧 seal 同尺寸


def digest(path: str) -> str:
    with open(path, "rb") as fh:
        return hashlib.sha256(fh.read()).hexdigest()


def png_size(path: str) -> tuple[int, int]:
    """读 IHDR 的宽高（PNG 头固定：8 字节签名 + 长度4 + 'IHDR' + W4 + H4）。"""
    with open(path, "rb") as fh:
        head = fh.read(24)
    if head[:8] != b"\x89PNG\r\n\x1a\n" or head[12:16] != b"IHDR":
        raise ValueError(f"{path} 不是合法 PNG")
    w, h = struct.unpack(">II", head[16:24])
    return w, h


def listing() -> int:
    for name in sorted(EXPECTED):
        path = os.path.join(FACE_DIR, f"seal-{name}.png")
        if not os.path.isfile(path):
            print(f"{name:<7} MISSING")
            continue
        print(f"{name:<7} {digest(path)}")
    return 0


def check_homology(bad: list[str]) -> None:
    """像素级同源：轮廓像应用图标、八档色相确实分开了。"""
    if not os.path.isfile(APPICON_PNG):
        bad.append(f"应用图标母图不存在：{APPICON_PNG}（头像声称是它换色，没有它无从对账）")
        return
    try:
        appicon = open(APPICON_PNG, "rb").read()
        app_mask = pi.alpha_mask(appicon)
        app_hue = pi.dominant_hue_deg(appicon)
    except pi.PngError as err:
        bad.append(f"应用图标母图解不开：{err}")
        return
    if app_hue is None:
        bad.append("应用图标母图没有饱和像素，主色相无从取值")

    hues: dict[str, int] = {}
    for name in EXPECTED:
        path = os.path.join(FACE_DIR, f"seal-{name}.png")
        if not os.path.isfile(path):
            continue
        try:
            data = open(path, "rb").read()
            ratio = pi.iou(app_mask, pi.alpha_mask(data))
            hue = pi.dominant_hue_deg(data)
        except pi.PngError as err:
            bad.append(f"seal-{name}.png 像素判据跳过：{err}")
            continue
        if ratio < pi.IOU_MIN_SAME_ART:
            bad.append(
                f"seal-{name}.png 与应用图标不是同一张图：轮廓 IoU={ratio:.4f}"
                f"（阈值 {pi.IOU_MIN_SAME_ART}，实测同源 0.97 / 换图 0.62）"
            )
        if hue is None:
            bad.append(f"seal-{name}.png 没有饱和像素（整张是灰的？转色那一步没生效）")
            continue
        hues[name] = hue
        gap = pi.hue_gap_deg(hue, app_hue) if app_hue is not None else None
        if gap is None:
            continue
        if name == "amber":
            # bk HUES 里 amber 的 delta = 0，它就该等于母图色相
            if gap > pi.HUE_BRAND_MAX_DEG:
                bad.append(
                    f"seal-amber.png 本应等于应用图标原色（bk HUES 里 amber delta=0），"
                    f"实测色相差 {gap}° > {pi.HUE_BRAND_MAX_DEG}°"
                )
        elif gap < pi.HUE_SEP_MIN_DEG:
            bad.append(
                f"seal-{name}.png 色相只比应用图标偏了 {gap}°（应 ≥ {pi.HUE_SEP_MIN_DEG}°），"
                "等于没换色"
            )

    names = sorted(hues)
    for i in range(len(names)):
        for j in range(i + 1, len(names)):
            gap = pi.hue_gap_deg(hues[names[i]], hues[names[j]])
            if gap < pi.HUE_SEP_MIN_DEG:
                bad.append(
                    f"seal-{names[i]}.png 与 seal-{names[j]}.png 主色相差仅 {gap}°"
                    f"（应 ≥ {pi.HUE_SEP_MIN_DEG}°）—— 两色会撞成一张脸"
                )


def verify() -> int:
    bad: list[str] = []
    for name, want in EXPECTED.items():
        path = os.path.join(FACE_DIR, f"seal-{name}.png")
        if not os.path.isfile(path):
            bad.append(f"seal-{name}.png 不存在")
            continue
        try:
            w, h = png_size(path)
        except (ValueError, struct.error) as err:
            bad.append(f"seal-{name}.png: {err}")
            continue
        if (w, h) != (SIDE_PX, SIDE_PX):
            bad.append(f"seal-{name}.png 尺寸 {w}x{h}，应为 {SIDE_PX}x{SIDE_PX}")
        got = digest(path)
        if got != want:
            bad.append(
                f"seal-{name}.png 字节漂移\n"
                f"    期望 {want}\n    实际 {got}\n"
                f"    正确做法：从 panel-bk/src/assets/avatars/ghost-{name}.png 逐字节拷贝，"
                f"不要在本仓重采样/重压缩（然后更新本脚本的 EXPECTED）"
            )
    # 反向：不该再有按 agent 特供的重复资产（claude→coral、qoder→azure 是代码表，不是文件）
    for stray in ("seal-claude.png", "seal-qoder.png"):
        if os.path.isfile(os.path.join(FACE_DIR, stray)):
            bad.append(
                f"{stray} 又回来了：它是「同一张幽灵换个色」的重复拷贝，"
                f"色由 RoleColor→seal 名表决定，不该按 agent 造第二份资产"
            )
    check_homology(bad)

    if bad:
        for line in bad:
            print(f"error: {line}", file=sys.stderr)
        return 1
    print(
        f"OK: 8 张头像资产与 panel-bk 产物逐字节一致（{SIDE_PX}x{SIDE_PX}），"
        f"且轮廓与 appicon.png 同源、八档色相两两相差 ≥{pi.HUE_SEP_MIN_DEG:.0f}°"
    )
    return 0


def main() -> int:
    if "--list" in sys.argv[1:]:
        return listing()
    return verify()


if __name__ == "__main__":
    sys.exit(main())
