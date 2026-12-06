//! Module providing utility functions to retrieve the colors used within our ui system and
//! designs.
//! These colors can be further understood here:
//! https://docs.google.com/document/d/1YMovEoXsPRziPk99a4i9LZNEKGm_rjEyzhcHsFkT3ac/edit.

use cuteui::color::ColorU;
use getset::Getters;
use serde::{Deserialize, Serialize};
use panelui::color::ColorU;

use self::internal_colors::{
    accent_overlay_2, fg_overlay_1, fg_overlay_2, fg_overlay_3, neutral_1, neutral_2, neutral_3,
    neutral_4,
};
use super::{AnsiColor, AnsiColorIdentifier, Fill, TerminalColors, PanelTheme};
use crate::ui::color::blend::Blend;
use crate::ui::color::contrast::{pick_best_foreground_color, MinimumAllowedContrast};
use crate::ui::color::Opacity;

const BLOCK_SELECTION_OPACITY: Opacity = 10;

#[derive(Serialize, Copy, Clone, Debug, Deserialize, Getters, PartialEq, Eq)]
#[get = "pub"]
// TODO handle optional fields (so users can specify some and not all)
pub struct CustomDetails {
    pub main_text_opacity: Opacity,
    pub sub_text_opacity: Opacity,
    pub hint_text_opacity: Opacity,
    pub disabled_text_opacity: Opacity,

    pub foreground_button_opacity: Opacity, // foreground color overlay on the std button
    pub accent_button_opacity: Opacity,     // foreground color overlay on the active button
    pub button_hover_opacity: Opacity,      // foreground color overlay on the button
    pub button_click_opacity: Opacity,      // bg color overlay on the button

    pub keybinding_row_overlay_opacity: Opacity,

    pub welcome_tips_completion_overlay_opacity: Opacity,
}

const DARKER_DETAILS: CustomDetails = CustomDetails {
    main_text_opacity: 90,
    sub_text_opacity: 60,
    hint_text_opacity: 40,
    disabled_text_opacity: 20,

    foreground_button_opacity: 30,
    accent_button_opacity: 0,
    button_hover_opacity: 10,
    button_click_opacity: 20,

    keybinding_row_overlay_opacity: 40,

    welcome_tips_completion_overlay_opacity: 90,
};

/// 浅色主题（白底 + 深字）专用的一套透明度取值。
///
/// 为什么不能直接复用 DARKER_DETAILS：这些 opacity 语义是「font_color 叠在背景上的不透明度 %」，
/// 混合结果永远朝背景色靠拢。暗色态下背景近黑、字偏淡只会更接近黑，视觉上是「变弱」；而浅色态
/// 背景近白、同一个低 alpha 会把深字往白里拉，实测（foreground #111111 / background #FFFFFF）：
/// sub 60% → #707070，对白底仅 4.95:1、落到 surface_2(#E6E6E6) 上只剩 3.97:1；hint 40% → #A0A0A0
/// 只有 2.61:1；disabled 20% → #CFCFCF 只有 1.56:1 —— 这正是「浅色主题看不清」的直接来源。
/// 因此文字四档必须整体上调，把对比度拉回 WCAG 门槛之上。
const LIGHTER_DETAILS: CustomDetails = CustomDetails {
    // main 100：#111111 对白底 18.88:1，正文彻底不吃衰减（原 90% 为 14.55:1，本身够用，但既然
    // 浅色没有「压暗一点更像环境光」的需求，取满值换取 surface_3 等深底上的余量）。
    main_text_opacity: 100,
    // sub 80：#414141 对白底 10.21:1、对 surface_2 8.18:1，稳过正文 4.5:1 要求（原 60% 在
    // surface_2 上已跌破 4.5，属于「副标题糊掉」那一条）。
    sub_text_opacity: 80,
    // hint 60：#707070 对白底 4.95:1 —— 提示文案按正文标准达标即可，不必抢 main 的层级
    // （原 40% 只有 2.61:1，低于非文本 3:1 下限，就是「placeholder 看不见」）。
    hint_text_opacity: 60,
    // disabled 40：#A0A0A0 对白底 2.61:1。刻意与暗色态 disabled(20%→#CCCCCC，1.56:1) 保持同构：
    // 禁用态的语义是「可读但明确不可点」，若抬到 3:1 会和 hint 撞层级，反而丢失状态区分。
    disabled_text_opacity: 40,

    // foreground_button 40：std 按钮底 = background 上铺前景 → #A0A0A0，白字对其 2.61:1
    // （原 30% → #B8B8B8，白字仅 1.98:1，白底应用里「灰按钮 + 白字」直接糊）。抬到 40 是
    // 在不把次要按钮做成黑块的前提下能取到的最稳一档。
    foreground_button_opacity: 40,
    // accent_button 保持 0：浅色态 accent 已换成对白底 ≥4.5:1 的深青（见 default_themes 的
    // light_theme），再叠前景只会让主按钮发灰、削弱「唯一强调动作」的地位。
    accent_button_opacity: 0,
    // hover 15：落在 surface_2(#E6E6E6) 上得到 #C6C6C6，相对底色 ΔL≈0.055；原 10% 只得 #D1D1D1
    // （ΔL≈0.025），白底上几乎看不出变化，就是「hover 没反应」。浅色态交互反馈只能靠明度微降
    // 表达，再加就与选中态撞车，故取 15。
    button_hover_opacity: 15,
    // click 25：保证同一元素 hover(15) < click(25) 的单调压感（surface_2 上 #C6C6C6→#B1B1B1）。
    // 它同时是 dark_overlay 的不透明度来源，翻白后在浅底上表现为提亮，见 overlay_fill。
    button_click_opacity: 25,

    // keybinding_row_overlay 55：本 token 在浅色态随 overlay_fill 翻成白色系，用途从「把整行压暗」
    // 变成「把浮层卡片从模糊背景里提亮剥离」，数值不再与暗色态的 40 同义，故单独定档：55% 白覆盖
    // 在 neutral_1(#F2F2F2) 上得到 #F9F9F9，与未覆盖行可辨，同时其上 main_text(#111) 仍有 17:1。
    keybinding_row_overlay_opacity: 55,

    // welcome_tips_completion_overlay 95：本 token 不参与明暗翻转，它就是 surface_2 自身的不透明度，
    // 用来盖住提示卡背后内容。surface_2 在白底主题里是很淡的灰（#E6E6E6），与原背景 #FFFFFF 只差
    // 1.25:1，90% 覆盖时仍透出约 10% 的背景内容形成鬼影；抬到 95% 基本消隐，又保留一丝透明感。
    welcome_tips_completion_overlay_opacity: 95,
};

impl CustomDetails {
    pub fn darker_details() -> Self {
        DARKER_DETAILS
    }
    pub fn lighter_details() -> Self {
        LIGHTER_DETAILS
    }
}

impl Default for CustomDetails {
    fn default() -> Self {
        DARKER_DETAILS
    }
}

// Core colors
impl PanelTheme {
    pub fn accent(&self) -> Fill {
        self.accent
    }

    pub fn foreground(&self) -> Fill {
        Fill::Solid(self.foreground)
    }

    /// Background color for large backgrounds like that of the terminal view.
    /// Allows gradients because these are meant to be very large surfaces.
    pub fn background(&self) -> Fill {
        self.background
    }

    pub fn terminal_colors(&self) -> &TerminalColors {
        &self.terminal_colors
    }

    /// Background color for UI elements that need to stand out from the main
    /// `background()` color and the `surface_1()`` and `surface_2()`` backgrounds.
    /// Doesn't allow gradients because these surfaces will often be too small
    /// for the gradients to look appealing.
    pub fn surface_3(&self) -> Fill {
        Fill::Solid(neutral_3(self))
    }

    /// Background color for UI elements that need to stand out from the main
    /// `background()` color and the `surface_1()` color.
    /// Doesn't allow gradients because these surfaces will often be too small
    /// for the gradients to look appealing.
    pub fn surface_2(&self) -> Fill {
        Fill::Solid(neutral_2(self))
    }

    /// Background color for UI elements that need to stand out from the main
    /// `background()` color.
    /// Doesn't allow gradients because these surfaces will often be too small
    /// for the gradients to look appealing.
    pub fn surface_1(&self) -> Fill {
        Fill::Solid(neutral_1(self))
    }

    pub fn cursor(&self) -> Fill {
        self.cursor.unwrap_or(self.accent())
    }

    pub fn ui_warning_color(&self) -> ColorU {
        ColorU::new(194, 128, 0, 255)
    }

    pub fn ui_error_color(&self) -> ColorU {
        ColorU::new(188, 54, 42, 255)
    }

    pub fn ui_yellow_color(&self) -> ColorU {
        ColorU::new(229, 160, 26, 255)
    }

    pub fn ui_green_color(&self) -> ColorU {
        ColorU::new(28, 160, 90, 255)
    }

    pub fn outline(&self) -> Fill {
        fg_overlay_2(self)
    }

    // text colors
    pub fn font_color(&self, background: impl Into<ColorU>) -> Fill {
        Fill::Solid(pick_best_foreground_color(
            background.into(),
            self.background().into(),
            self.foreground().into(),
            MinimumAllowedContrast::Text,
        ))
    }

    pub fn main_text_color(&self, background: Fill) -> Fill {
        internal_colors::text_main(self, background).into()
    }

    pub fn sub_text_color(&self, background: Fill) -> Fill {
        internal_colors::text_sub(self, background).into()
    }

    pub fn hint_text_color(&self, background: Fill) -> Fill {
        let details = self.details();
        self.font_color(background)
            .with_opacity(details.hint_text_opacity)
    }

    pub fn disabled_text_color(&self, background: Fill) -> Fill {
        internal_colors::text_disabled(self, background).into()
    }

    pub fn active_ui_text_color(&self) -> Fill {
        self.main_text_color(self.surface_2())
    }

    pub fn nonactive_ui_text_color(&self) -> Fill {
        self.sub_text_color(self.surface_2())
    }

    pub fn disabled_ui_text_color(&self) -> Fill {
        self.disabled_text_color(self.surface_2())
    }

    pub fn active_highlighted_text_color(&self) -> Fill {
        self.main_text_color(self.accent())
    }

    pub fn settings_import_config_hover_opacity(&self) -> Opacity {
        10
    }

    /// 交互遮罩（hover / 选中 / 拖拽占位 / 模糊背景压暗）的基色。
    ///
    /// 判据刻意用 `inferred_color_scheme()` 而不是 `Details::Lighter`：details 是「文字衰减档位」
    /// 的载体，由主题作者显式声明，而遮罩该不该翻白取决于**实际渲染出来的底色是深是浅**。
    /// Details::Custom 的自定义主题同样能推出前景明暗（它本来就是拿 foreground 颜色算的），
    /// 所以走同一条推断路径，既不用给 CustomDetails 加新字段、也不会让自定义主题漏翻。
    ///
    /// LightOnDark（浅字深底，即常规暗色主题）返回黑色 —— 与改动前逐字节一致，暗色观感零回归；
    /// DarkOnLight（深字浅底）返回白色：白底上再叠黑 20% 只会得到 #CCCCCC（对比 1.6:1），
    /// hover/选中几乎看不见，而用户感知到的「亮起来」需要的是往白里推的增量。
    fn overlay_fill(&self) -> Fill {
        match self.inferred_color_scheme() {
            ColorScheme::LightOnDark => Fill::black(),
            ColorScheme::DarkOnLight => Fill::white(),
        }
    }

    pub fn dark_overlay(&self) -> Fill {
        let details = self.details();
        self.overlay_fill()
            .with_opacity(details.button_click_opacity)
    }

    pub fn keybinding_row_overlay(&self) -> Fill {
        let details = self.details();
        self.overlay_fill()
            .with_opacity(details.keybinding_row_overlay_opacity)
    }

    pub fn welcome_tips_completion_overlay(&self) -> Fill {
        let details = self.details();
        self.surface_2()
            .with_opacity(details.welcome_tips_completion_overlay_opacity)
    }

    pub fn blurred_background_overlay(&self) -> Fill {
        // 70 沿用原值：暗色态仍是「黑 70% 压暗背景」，浅色态变成「白 70% 提亮雾化」，
        // 两者都足以把背景内容从前景卡片后面剥离出去，只是方向随底色翻转。
        self.overlay_fill().with_opacity(70)
    }
}

// Feature-specific theme colors
impl PanelTheme {
    pub fn foreground_button_color(&self) -> Fill {
        let details = self.details();
        self.background.blend(
            &self
                .foreground()
                .with_opacity(details.foreground_button_opacity),
        )
    }

    pub fn accent_button_color(&self) -> Fill {
        let details = self.details();
        self.accent.blend(
            &self
                .foreground()
                .with_opacity(details.accent_button_opacity),
        )
    }

    pub fn button_hover_opacity(&self, button: Fill) -> Fill {
        let details = self.details();
        button.blend(&self.foreground().with_opacity(details.button_hover_opacity))
    }

    pub fn split_pane_border_color(&self) -> Fill {
        fg_overlay_3(self)
    }

    pub fn accent_overlay(&self) -> Fill {
        accent_overlay_2(self)
    }

    pub fn surface_overlay_3(&self) -> Fill {
        fg_overlay_3(self)
    }

    pub fn surface_overlay_2(&self) -> Fill {
        fg_overlay_2(self)
    }

    pub fn surface_overlay_1(&self) -> Fill {
        fg_overlay_1(self)
    }

    pub fn yellow_overlay_1(&self) -> Fill {
        let yellow: Fill = self.ui_yellow_color().into();
        yellow.with_opacity(10)
    }

    pub fn green_overlay_1(&self) -> Fill {
        let green: Fill = self.ansi_fg_green().into();
        green.with_opacity(10)
    }

    pub fn green_overlay_2(&self) -> Fill {
        let green: Fill = self.ui_green_color().into();
        green.with_opacity(50)
    }

    pub fn block_selection_color(&self) -> Fill {
        accent_overlay_2(self)
    }

    pub fn block_selection_as_context_background_color(&self) -> Fill {
        let color_fill: Fill = self.terminal_colors.normal.yellow.into();
        color_fill.with_opacity(BLOCK_SELECTION_OPACITY)
    }

    pub fn block_selection_as_context_border_color(&self) -> Fill {
        let color_fill: Fill = self.terminal_colors.normal.yellow.into();
        color_fill
    }

    // Although text selection colors aren't yet themed, declaring them in this file
    // will make it easier to theme text selection colors in the future!
    pub fn text_selection_color(&self) -> Fill {
        Fill::Solid(ColorU::new(118, 167, 250, (0.4 * 255.) as u8))
    }

    pub fn text_selection_as_context_color(&self) -> Fill {
        self.ansi_overlay_2(self.terminal_colors.normal.yellow)
            .into()
    }

    pub fn find_bar_button_selection_color(&self) -> Fill {
        accent_overlay_2(self)
    }

    pub fn failed_block_color(&self) -> Fill {
        Fill::Solid(self.terminal_colors().normal.red.into())
    }

    pub fn active_ui_detail(&self) -> Fill {
        self.main_text_color(self.surface_2())
    }
    pub fn nonactive_ui_detail(&self) -> Fill {
        self.disabled_text_color(self.surface_2())
    }

    /// We apply an overlay over the terminal view background. The default overlay opacity is low
    /// so it doesn't conflict with window opacity adjustments.
    pub fn ai_blocks_overlay(&self) -> Fill {
        fg_overlay_1(self)
    }

    /// We apply an overlay over the terminal view background. The default overlay opacity is low
    /// so it doesn't conflict with window opacity adjustments.
    pub fn restored_blocks_overlay(&self) -> Fill {
        fg_overlay_2(self)
    }

    /// We apply an overlay over the terminal view background. The default overlay opacity is low
    /// so it doesn't conflict with window opacity adjustments.
    pub fn restored_ai_blocks_overlay(&self) -> Fill {
        fg_overlay_3(self)
    }

    pub fn inactive_pane_overlay(&self) -> Fill {
        fg_overlay_2(self)
    }

    pub fn subshell_background(&self) -> Fill {
        Fill::Solid(neutral_4(self))
    }

    pub fn block_banner_background(&self) -> Fill {
        Fill::Solid(neutral_3(self))
    }

    /// Background color for tooltips.
    /// Uses neutral_6 for better contrast with text.
    pub fn tooltip_background(&self) -> ColorU {
        internal_colors::neutral_6(self)
    }
}

// ANSI color blends
impl PanelTheme {
    pub fn ansi_bg(&self, ansi_color: AnsiColor) -> ColorU {
        let ansi_fill = Fill::from(ansi_color);
        self.background()
            .blend(&ansi_fill.with_opacity(50))
            .into_solid()
    }

    pub fn ansi_fg(&self, ansi_color: AnsiColor) -> ColorU {
        let ansi_fill = Fill::from(ansi_color);
        self.foreground()
            .blend(&ansi_fill.with_opacity(50))
            .into_solid()
    }

    pub fn ansi_overlay_1(&self, ansi_color: AnsiColor) -> ColorU {
        Fill::from(ansi_color).with_opacity(10).into_solid()
    }

    pub fn ansi_overlay_2(&self, ansi_color: AnsiColor) -> ColorU {
        Fill::from(ansi_color).with_opacity(50).into_solid()
    }

    pub fn ansi_fg_red(&self) -> ColorU {
        self.ansi_fg(AnsiColorIdentifier::Red.to_ansi_color(&self.terminal_colors().normal))
    }

    pub fn ansi_bg_red(&self) -> ColorU {
        self.ansi_bg(AnsiColorIdentifier::Red.to_ansi_color(&self.terminal_colors().normal))
    }

    pub fn ansi_fg_blue(&self) -> ColorU {
        self.ansi_fg(AnsiColorIdentifier::Blue.to_ansi_color(&self.terminal_colors().normal))
    }

    pub fn ansi_fg_green(&self) -> ColorU {
        self.ansi_fg(AnsiColorIdentifier::Green.to_ansi_color(&self.terminal_colors().normal))
    }

    pub fn ansi_bg_green(&self) -> ColorU {
        self.ansi_bg(AnsiColorIdentifier::Green.to_ansi_color(&self.terminal_colors().normal))
    }

    pub fn ansi_fg_yellow(&self) -> ColorU {
        self.ansi_fg(AnsiColorIdentifier::Yellow.to_ansi_color(&self.terminal_colors().normal))
    }

    pub fn ansi_bg_magenta(&self) -> ColorU {
        self.ansi_bg(AnsiColorIdentifier::Magenta.to_ansi_color(&self.terminal_colors().normal))
    }

    pub fn ansi_fg_magenta(&self) -> ColorU {
        self.ansi_fg(AnsiColorIdentifier::Magenta.to_ansi_color(&self.terminal_colors().normal))
    }

    pub fn ansi_bg_yellow(&self) -> ColorU {
        self.ansi_bg(AnsiColorIdentifier::Yellow.to_ansi_color(&self.terminal_colors().normal))
    }

    pub fn ansi_fg_cyan(&self) -> ColorU {
        self.ansi_fg(AnsiColorIdentifier::Cyan.to_ansi_color(&self.terminal_colors().normal))
    }
}

/// Internal color system tokens, defined in "Colors" [Figma project](https://www.figma.com/design/dnvTdLbfFaosFSP00F30S0/Colors).
/// Should not be used directly outside of reusable components. Use color methods on `PanelTheme` instead.
pub mod internal_colors {
    use panelui::color::ColorU;

    use super::{Fill, PanelTheme};
    use crate::ui::color::blend::Blend;
    use crate::ui::color::coloru_with_opacity;

    /// Calculates the font color based on contrast needs for text legibility.
    /// The font color is a mixture of the `panel_theme`'s background and foreground
    /// colors, and the supplied `background` color.
    fn font_color(panel_theme: &PanelTheme, background: impl Into<ColorU>) -> ColorU {
        panel_theme.font_color(background).into_solid()
    }

    /// Used for UI elements like buttons to which we want to call attention.
    /// Allows gradients so shouldn't be used for small elements.
    pub fn accent(panel_theme: &PanelTheme) -> Fill {
        panel_theme.accent()
    }

    /// Hover state for UI elements like buttons to which we want to call attention.
    /// Allows gradients so shouldn't be used for small elements.
    pub fn accent_hover(panel_theme: &PanelTheme) -> Fill {
        panel_theme
            .accent()
            .blend(&panel_theme.foreground().with_opacity(40))
    }

    /// Pressed state for UI elements like buttons
    /// to which we want to call attention.
    /// Allows gradients so shouldn't be used for small elements.
    #[allow(dead_code)]
    pub fn accent_pressed(panel_theme: &PanelTheme) -> Fill {
        panel_theme
            .accent()
            .blend(&panel_theme.background().with_opacity(30))
    }

    /// The color of most text throughout the UI.
    pub fn text_main(panel_theme: &PanelTheme, background: impl Into<ColorU>) -> ColorU {
        coloru_with_opacity(font_color(panel_theme, background), 90)
    }

    /// The color of subheaders and similar lower priority text.
    pub fn text_sub(panel_theme: &PanelTheme, background: impl Into<ColorU>) -> ColorU {
        coloru_with_opacity(font_color(panel_theme, background), 60)
    }

    /// The color of text elements that are disabled or the lowest priority.
    pub fn text_disabled(panel_theme: &PanelTheme, background: impl Into<ColorU>) -> ColorU {
        coloru_with_opacity(font_color(panel_theme, background), 40)
    }

    // TODO (roland): evaluate whether text_disabled above is intentionally different or if it should be consolidated with this
    // which matches figma mocks.
    pub fn semantic_text_disabled(panel_theme: &PanelTheme) -> ColorU {
        panel_theme
            .background()
            .blend(&fg_overlay_5(panel_theme))
            .into()
    }

    pub fn neutral_1(panel_theme: &PanelTheme) -> ColorU {
        panel_theme
            .background()
            .blend(&panel_theme.foreground().with_opacity(5))
            .into_solid()
    }

    pub fn neutral_2(panel_theme: &PanelTheme) -> ColorU {
        panel_theme
            .background()
            .blend(&panel_theme.foreground().with_opacity(10))
            .into_solid()
    }

    pub fn neutral_3(panel_theme: &PanelTheme) -> ColorU {
        panel_theme
            .background()
            .blend(&panel_theme.foreground().with_opacity(15))
            .into_solid()
    }

    pub fn neutral_4(panel_theme: &PanelTheme) -> ColorU {
        panel_theme
            .background()
            .blend(&panel_theme.foreground().with_opacity(20))
            .into_solid()
    }

    pub fn neutral_5(panel_theme: &PanelTheme) -> ColorU {
        panel_theme
            .background()
            .blend(&panel_theme.foreground().with_opacity(40))
            .into_solid()
    }

    pub fn neutral_6(panel_theme: &PanelTheme) -> ColorU {
        panel_theme
            .background()
            .blend(&panel_theme.foreground().with_opacity(60))
            .into_solid()
    }

    pub fn neutral_7(panel_theme: &PanelTheme) -> ColorU {
        panel_theme
            .background()
            .blend(&panel_theme.foreground().with_opacity(90))
            .into_solid()
    }

    pub fn fg_overlay_1(panel_theme: &PanelTheme) -> Fill {
        panel_theme.foreground().with_opacity(5)
    }

    pub fn fg_overlay_2(panel_theme: &PanelTheme) -> Fill {
        panel_theme.foreground().with_opacity(10)
    }

    pub fn fg_overlay_3(panel_theme: &PanelTheme) -> Fill {
        panel_theme.foreground().with_opacity(15)
    }

    pub fn fg_overlay_4(panel_theme: &PanelTheme) -> Fill {
        panel_theme.foreground().with_opacity(20)
    }

    pub fn fg_overlay_5(panel_theme: &PanelTheme) -> Fill {
        panel_theme.foreground().with_opacity(40)
    }

    pub fn fg_overlay_6(panel_theme: &PanelTheme) -> Fill {
        panel_theme.foreground().with_opacity(60)
    }

    pub fn fg_overlay_7(panel_theme: &PanelTheme) -> Fill {
        panel_theme.foreground().with_opacity(90)
    }

    pub fn accent_bg_strong(panel_theme: &PanelTheme) -> Fill {
        Fill::Solid(panel_theme.background().into_solid())
            .blend(&panel_theme.accent().with_opacity(60))
    }

    pub fn accent_bg(panel_theme: &PanelTheme) -> Fill {
        Fill::Solid(panel_theme.background().into_solid())
            .blend(&panel_theme.accent().with_opacity(40))
    }

    pub fn accent_fg_strong(panel_theme: &PanelTheme) -> Fill {
        panel_theme
            .foreground()
            .blend(&panel_theme.accent().with_opacity(60))
    }

    pub fn accent_fg(panel_theme: &PanelTheme) -> Fill {
        panel_theme
            .foreground()
            .blend(&panel_theme.accent().with_opacity(40))
    }

    pub fn accent_overlay_1(panel_theme: &PanelTheme) -> Fill {
        panel_theme.accent().with_opacity(10)
    }

    pub fn accent_overlay_2(panel_theme: &PanelTheme) -> Fill {
        panel_theme.accent().with_opacity(25)
    }

    pub fn accent_overlay_3(panel_theme: &PanelTheme) -> Fill {
        panel_theme.accent().with_opacity(40)
    }

    pub fn accent_overlay_4(panel_theme: &PanelTheme) -> Fill {
        panel_theme.accent().with_opacity(60)
    }
}
