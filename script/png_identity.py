#!/usr/bin/env python3
"""纯标准库的「这两张图是不是同一个东西」判据 —— 给头像/图标闸门用。

## 为什么要有这个模块

头像与 Dock 图标的缺陷有一个共同形态：**不是报错，而是画了另一张图**。
2026-12-08 实测到的两例都属此类，且当时任何闸门都拦不住：

1. 我们自制的 8 张 `seal-*.png` 与 panel-bk 的 `ghost-*.png` **8/8 字节不同**，
   右下角带白色弧边（肉眼可见）——拦得住它的只有字节比对；
2. `app/channels/panel/icon/Panel.icns` 在融合分支上是**上一代旧图**（本分支
   `ff5c9946…`/719107B），而 `no-padding/*.png` 七个渠道全部已同步成新幽灵，
   于是 `generate_icons.py --verify` 与 `panel_icon.sh` 的四条产物级验收**全绿**
   （它们只比 canonical 自己派生的那批文件），Dock 里却是另一张脸。

第 2 类缺陷的通用判据不是「字节相同」，而是「**同一张图的轮廓 + 只是换了色**」。
本模块提供这个判据：PNG 解码（含 16-bit）、alpha 轮廓、主色相、`.icns` 条目遍历。

## 口径

- **只校验，不加工**：绝不写回任何像素，也不做 resize 落盘。
- 轮廓比对用**最近邻**取值（`x*step, y*step`），不用插值——插值会让阈值随
  缩放算法漂移，判据就不可复现了。
- 阈值来自本机实测（见 `MEASURED`），不是拍的；调高即改判据，属篡改锚点。

    python3 script/png_identity.py <a.png> <b.png>   # 手工对账两张图
"""

from __future__ import annotations

import os
import struct
import sys
import zlib

PNG_SIG = b"\x89PNG\r\n\x1a\n"
ICNS_MAGIC = b"icns"

# 2026-12-08 本机实测（128×128 最近邻网格）：
#   appicon.png（= panel-bk buildResources/icon.png）↔ 八张 seal-*.png 轮廓 IoU = 0.9707
#   Panel.icns(master) 的 ic10 与 appicon.png 逐字节相同（md5 011af52b321e…）
#   Panel.icns(本分支修复前) 与 appicon.png 轮廓 IoU = 0.6207（整幅不透明、主色相青蓝）
# 于是「同源」下界取 0.95、「不同源」上界远在 0.63 一带，中间有 0.32 的空档。
IOU_MIN_SAME_ART = 0.95
# 八色主色相实测（0-255 标度）：coral 5 / amber 17 / sand 47 / lime 70 /
# teal 109 / azure 134 / violet 191 / rose 230 —— 最小两两间隔 12（≈16.9°）。
HUE_SEP_MIN_DEG = 12.0
# amber 是 bk HUES 里 delta=0 的那档，应与源图标同色相。
HUE_BRAND_MAX_DEG = 8.0
ALPHA_THRESHOLD = 24  # 低于此视为背景（与 gui_drive 的脸区判据同量级）


class PngError(ValueError):
    """不是我们能解的 PNG（签名错/隔行/位深色型不支持）。"""


def ihdr(data: bytes) -> tuple[int, int, int, int, int]:
    """返回 (w, h, depth, colorType, interlace)；顺带挡住「不是 PNG」。"""
    if data[:8] != PNG_SIG or len(data) < 33 or data[12:16] != b"IHDR":
        raise PngError("不是合法 PNG（签名或 IHDR 缺失）")
    # IHDR 数据段固定 13 字节：W4 H4 depth1 colortype1 compression1 filter1 interlace1
    w, h, depth, ctype, _comp, _filt, interlace = struct.unpack(">IIBBBBB", data[16:29])
    return w, h, depth, ctype, interlace


def decode_rgba(data: bytes, side: int | None = None) -> tuple[int, int, list[tuple[int, int, int, int]]]:
    """解码非隔行 RGBA/RGB PNG 为逐像素元组；`side` 给定时用最近邻降到 side×side。

    支持 8-bit 与 16-bit（panel-bk 的母图是 16-bit RGBA，`gen-avatars.mjs` 同款口径），
    五种 filter 全部还原——不还原拿到的是差分字节，颜色全是错的。
    """
    w, h, depth, ctype, interlace = ihdr(data)
    if interlace != 0:
        raise PngError(f"不支持隔行 PNG（interlace={interlace}）")
    if depth not in (8, 16) or ctype not in (2, 6):
        raise PngError(f"只支持非隔行 8/16-bit RGB(A)，实际 depth={depth} colorType={ctype}")

    idat = bytearray()
    off = 8
    while off + 8 <= len(data):
        ln = struct.unpack(">I", data[off : off + 4])[0]
        typ = data[off + 4 : off + 8]
        if typ == b"IDAT":
            idat += data[off + 8 : off + 8 + ln]
        off += 12 + ln
    raw = zlib.decompress(bytes(idat))

    channels = 4 if ctype == 6 else 3
    sample = depth // 8
    bpp = channels * sample
    stride = w * bpp
    expected = h * (stride + 1)
    if len(raw) != expected:
        raise PngError(f"IDAT 解出来 {len(raw)}B，期望 {expected}B")

    # 16-bit 取每样本的高字节降位（与 bk 生成脚本一致）：通道间隔 = sample 字节
    ch_off = [k * sample for k in range(4)]

    prev = bytearray(stride)
    rows: list[bytearray] = []
    for y in range(h):
        base = y * (stride + 1)
        filt = raw[base]
        line = raw[base + 1 : base + 1 + stride]
        cur = bytearray(stride)
        for x in range(stride):
            a = cur[x - bpp] if x >= bpp else 0
            b = prev[x]
            c = prev[x - bpp] if x >= bpp else 0
            v = line[x]
            if filt == 0:
                val = v
            elif filt == 1:
                val = v + a
            elif filt == 2:
                val = v + b
            elif filt == 3:
                val = v + ((a + b) >> 1)
            elif filt == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                val = v + (a if pa <= pb and pa <= pc else (b if pb <= pc else c))
            else:
                raise PngError(f"未知 filter={filt}（行 {y}）")
            cur[x] = val & 0xFF
        rows.append(cur)
        prev = cur

    step = 1 if side is None else max(1, min(w, h) // side)
    cols = range(0, w, step)
    pixel_rows: list[list[tuple[int, int, int, int]]] = []
    for y in range(0, h, step):
        row = rows[y]
        out = []
        for x in cols:
            i = x * bpp
            r, g, b = row[i + ch_off[0]], row[i + ch_off[1]], row[i + ch_off[2]]
            a = row[i + ch_off[3]] if channels == 4 else 0xFF
            out.append((r, g, b, a))
        pixel_rows.append(out)
    gw, gh = len(cols), len(pixel_rows)
    px = [p for line in pixel_rows for p in line]
    return gw, gh, px


def alpha_mask(path_or_bytes, side: int = 128, thresh: int = ALPHA_THRESHOLD) -> frozenset[tuple[int, int]]:
    """轮廓：不透明度高于阈值的格子集合（最近邻取值，保证判据可复现）。"""
    data = path_or_bytes if isinstance(path_or_bytes, (bytes, bytearray)) else open(path_or_bytes, "rb").read()
    gw, gh, px = decode_rgba(bytes(data), side=side)
    return frozenset(
        (x, y) for y in range(gh) for x in range(gw) if px[y * gw + x][3] > thresh
    )


def iou(a: frozenset, b: frozenset) -> float:
    union = len(a | b)
    return len(a & b) / union if union else 0.0


def dominant_hue_deg(path_or_bytes, side: int = 64) -> int | None:
    """饱和像素的中位色相（0-359°）。

    取中位数而不是均值：色相是环量的，均值会把 350° 和 10° 平均成 180°。
    只统计 sat>30/255 且 val>30/255 的像素——砖底与中性高光是低饱和像素，
    把它们算进来会把主色相拽偏（bk 的 `gen-avatars.mjs` 同一判断）。
    """
    data = path_or_bytes if isinstance(path_or_bytes, (bytes, bytearray)) else open(path_or_bytes, "rb").read()
    gw, gh, px = decode_rgba(bytes(data), side=side)
    hues: list[int] = []
    for r, g, b, a in px:
        if a <= ALPHA_THRESHOLD:
            continue
        mx, mn = max(r, g, b), min(r, g, b)
        if mx == 0 or (mx - mn) * 255 // mx <= 30 or mx <= 30:
            continue
        d = mx - mn
        if mx == r:
            hh = ((g - b) / d + (6 if g < b else 0)) / 6
        elif mx == g:
            hh = ((b - r) / d + 2) / 6
        else:
            hh = ((r - g) / d + 4) / 6
        hues.append(round(((hh % 1.0)) * 360))
    if not hues:
        return None
    hues.sort()
    return hues[len(hues) // 2]


def hue_gap_deg(a: int, b: int) -> int:
    """环量色相距离（0-180）。"""
    d = abs(a - b) % 360
    return min(d, 360 - d)


def icns_entries(path: str) -> list[tuple[str, bytes]]:
    """遍历 `.icns` 容器，返回 (类型标签, 载荷)。icns 头：magic + 总长 + 若干 (tag,len,payload)。"""
    raw = open(path, "rb").read()
    if raw[:4] != ICNS_MAGIC:
        raise PngError(f"{path} 不是 icns（magic={raw[:4]!r}）")
    out: list[tuple[str, bytes]] = []
    off = 8
    while off + 8 <= len(raw):
        tag = raw[off : off + 4].decode("latin1")
        ln = struct.unpack(">I", raw[off + 4 : off + 8])[0]
        if ln < 8 or off + ln > len(raw):
            break
        out.append((tag, raw[off + 8 : off + ln]))
        off += ln
    return out


def icns_largest_png(path: str) -> tuple[str, bytes]:
    """取 icns 里尺寸最大的 PNG 档（macOS 1024 档是 ic10；旧管线可能是 ic09/ic14）。"""
    best: tuple[int, str, bytes] | None = None
    for tag, body in icns_entries(path):
        if body[:8] != PNG_SIG:
            continue
        try:
            w, _h, _d, _c, _i = ihdr(body)
        except PngError:
            continue
        if best is None or w > best[0]:
            best = (w, tag, body)
    if best is None:
        raise PngError(f"{path} 里没有任何 PNG 档")
    return best[1], best[2]


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print(__doc__)
        return 2
    a, b = argv
    ma, mb = alpha_mask(a), alpha_mask(b)
    ha, hb = dominant_hue_deg(a), dominant_hue_deg(b)
    ratio = iou(ma, mb)
    print(f"{os.path.basename(a)} vs {os.path.basename(b)}")
    print(f"  轮廓 IoU(最近邻128) = {ratio:.4f}   阈值 {IOU_MIN_SAME_ART}")
    print(f"  主色相 = {ha}° / {hb}°   色相差 = {hue_gap_deg(ha, hb) if ha is not None and hb is not None else 'n/a'}°")
    print(f"  同源判定 = {'同一张图' if ratio >= IOU_MIN_SAME_ART else '不是同一张图'}")
    return 0 if ratio >= IOU_MIN_SAME_ART else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
