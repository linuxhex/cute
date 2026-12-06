# Panel 应用图标

**口径（2026-12-05 用户拍板）：图标一律直接用 panel-bk 的产物 —— 不白边、不重采样、
不做任何图像处理。** 本目录里的文件是逐字节拷贝，不是生成物。

## 来源链

```
rakazo (https://github.com/elie222/rakazo, Apache-2.0)
  apps/desktop/assets/icon-macos.png   透明背景 + 圆角 + 留白的规范 mac 图标
    └─> panel-bk/buildResources/       由 panel-bk/scripts/gen-icons.mjs 出产物
          └─> 本目录 + app/channels/<channel>/icon/no-padding/
```

授权：图标属 Apache-2.0 资产，**随应用外发时保留上面的来源声明**（与 panel-bk
`buildResources/README.md` 同一口径）。

两个容易踩的坑：

- 别用 rakazo 同目录的 `icon.png`：那是黑底、幽灵铺满画布的品牌图，直接进 Dock
  会是个带黑方块的糊图标（panel-bk 的生成器注释里也写了这条）。
- 别给图标加白边/阴影/光晕：历史上 `script/optimize_logo.py` 会往
  `app/assets/bundled/png/logoimg.png` 写"去白边 + 阴影 + 光晕"的处理结果，
  实际产出就是一块白底，About 页面显示的就是它。该脚本已删除。

## 文件清单

| 文件 | 尺寸 | 用途 |
|---|---|---|
| `no-padding/{16,32,48,64,128,256,512}x*.png` | 各自同名 | cargo bundle 图标、Linux hicolor 主题树 |
| `no-padding/icon.ico` | 容器内 7 条：16/24/32/48/64/128/256 | `app/build.rs` 的 Windows 资源图标 |
| `Panel.icns` | iconset 十档（含 512@2x） | 旧式 mac 图标回退 |
| `AppIcon.icon/` | Assets/4-2.png = 1024 | `script/compile_icon` 用 actool 编 `Assets.car`，macOS 自适应图标 |

`icon.ico` 是手工容器：ICO 头 + 目录项，PNG 负载逐字节保留（不重编码）。
早先用 PIL 生成的那份只有 1 个 16×16 条目，Windows 实际拿到的是 16px 放大图。

## 白边的真正来源：`AppIcon.icon/icon.json` 的 `fill`

**白边从来不在图里**（源图与所有派生 PNG 实测 0 个白像素），而是 `actool` 编译
`.icon` 时给图层垫的一块**默认浅色底板**。panel-bk 是 Electron，走 `iconutil`
直出 icns，没有这一步，所以它看起来"没有白边"。

必须显式声明透明填充，否则 Dock 会显示"白圆角方块 + 内嵌深色板 + 幽灵"：

```json
"fill" : { "automatic-gradient" : "extended-srgb:0.00000,0.00000,0.00000,0.00000" }
```

实测（`NSWorkspace.iconForFile_` 取 LaunchServices 解析结果，即 Dock 真值）：

| 配置 | 白色占比 |
|---|---|
| 无 `fill` 键（改前） | **19.55%** |
| `fill.automatic-gradient` 全透明（现在） | **1.46%** |
| panel-bk 的 app 对照 | 1.52% |

两个坑：`{"standard": "...alpha 0..."}` 会让 actool **直接报错不出产物**；
`fill` 写错不会降级成"没图标"，而是**静默变白底**，肉眼在 CI 里看不出来。
所以 `python3 script/generate_icons.py --verify` 会把这个键当作硬校验项。

## 改图标怎么做

1. 换 `app/channels/panel/icon/no-padding/` 里的 canonical 文件（`panel` 渠道是唯一真源，
   见 `script/panel_icon.sh` 的 `PANEL_ICON_CHANNEL`）；
2. `python3 script/generate_icons.py` —— 纯字节同步到其余 5 个渠道；
3. `python3 script/generate_icons.py --verify` —— 校验一致性与 `icon.ico` 条目数。

不要在这条链路上加 resize / crop / blur / 描边。
