use panelui::platform::SystemTheme;
use panelui::AppContext;
use settings::macros::define_settings_group;
use settings::{RespectUserSyncSetting, Setting, SupportedPlatforms, SyncToCloud};

use crate::themes::theme::{RespectSystemTheme, SelectedSystemThemes, ThemeKind};

// Settings group for themes related settings.
// Note that we store just the information needed to derive the current
// theme state, which boils down to:
// ThemeKind: the theme to use when the system theme is off.
// UseSystemTheme: whether to respect the system theme.
// SelectedSystemThemes: the themes to use when the system theme is on.
define_settings_group!(ThemeSettings, settings: [
    theme_kind: Theme {
        type: ThemeKind,
        // Note that for new users, we now override this default value in SettingsInitializer
        // to set the default theme to Phenomenon.
        default: ThemeKind::default(),
        supported_platforms: SupportedPlatforms::ALL,
        sync_to_cloud: SyncToCloud::Globally(RespectUserSyncSetting::Yes),
        private: false,
        toml_path: "appearance.themes.theme",
        max_table_depth: 0,
        description: "The color theme.",
    },
    use_system_theme: UseSystemTheme {
        type: bool,
        // 默认不跟随系统：用固定的单一主题（theme_kind 默认 Dark），保持稳定不随 OS 明暗跳变。
        // 用户可在 设置→外观 打开「跟随系统」开关，按需让主题随 OS 切换。
        default: false,
        supported_platforms: SupportedPlatforms::ALL,
        sync_to_cloud: SyncToCloud::Globally(RespectUserSyncSetting::Yes),
        private: false,
        storage_key: "SystemTheme",
        toml_path: "appearance.themes.system_theme",
        description: "Whether to match the system light/dark theme.",
    },
    selected_system_themes: SystemThemes {
        type: SelectedSystemThemes,
        default: SelectedSystemThemes::default(),
        supported_platforms: SupportedPlatforms::ALL,
        sync_to_cloud: SyncToCloud::Globally(RespectUserSyncSetting::Yes),
        private: false,
        storage_key: "SelectedSystemThemes",
        toml_path: "appearance.themes.selected_system_themes",
        max_table_depth: 0,
        description: "The themes to use for system light and dark modes.",
    },
]);

impl Theme {
    fn current_value_is_syncable(&self) -> bool {
        self.value().is_custom_theme_reference_syncable()
    }
}

impl SystemThemes {
    fn current_value_is_syncable(&self) -> bool {
        let selected = self.value();
        selected.light.is_custom_theme_reference_syncable()
            && selected.dark.is_custom_theme_reference_syncable()
    }
}

/// Returns a derived value for whether to respect the system theme based on
/// the current theme settings.
pub fn respect_system_theme(theme_settings: &ThemeSettings) -> RespectSystemTheme {
    if *theme_settings.use_system_theme.value() {
        RespectSystemTheme::On(theme_settings.selected_system_themes.value().clone())
    } else {
        RespectSystemTheme::Off
    }
}

/// Returns the current theme kind based on the theme settings and the system theme.
///
/// `system_theme` 只在「跟随系统」打开时才参与判定：
/// * On(selected)：OS 明暗决定取 `selected.light` 还是 `selected.dark` 槽（OS 联动优先）；
/// * Off：**完全忽略 `system_theme`**，直接用 `theme_kind` 的直写值。
///
/// Off 分支不碰 OS 的原因是产品口径——用户关掉「跟随系统」就是要一个钉死的主题，此刻
/// OS 明暗再参与判定会让主题钮的写入被外部状态覆盖（钮点了没反应）。本函数历史上正是
/// 这个语义，这里只做显式说明，防止后续改动把 OS 重新引回 Off 分支。
pub fn derived_theme_kind(theme_settings: &ThemeSettings, system_theme: SystemTheme) -> ThemeKind {
    let respect_system_theme = respect_system_theme(theme_settings);
    match respect_system_theme {
        RespectSystemTheme::On(selected_system_themes) => match system_theme {
            SystemTheme::Light => selected_system_themes.light.clone(),
            SystemTheme::Dark => selected_system_themes.dark.clone(),
        },
        RespectSystemTheme::Off => theme_settings.theme_kind.value().clone(),
    }
}

/// Return the current theme kind based on the theme settings and active app context.
pub fn active_theme_kind(theme_settings: &ThemeSettings, app: &AppContext) -> ThemeKind {
    derived_theme_kind(theme_settings, app.system_theme())
}

/// 主题钮在「跟随系统关闭」时的目标值：按**实际渲染底色**在 Light ↔ Dark 两极间往返。
///
/// 产品口径先说清楚：跟随系统关掉时，OS 明暗一律不参与——本函数全程不读
/// `app.system_theme()`，唯一输入是「当前真底色」。否则用户钉死的主题会被外部状态覆盖，
/// 钮点了没反应。
///
/// 为什么不能沿用旧实现（拿 `active_theme_kind` 的枚举值反推目标）：Off 态下生效主题确实是
/// `theme_kind`，但 `theme_kind` 的存量值未必是「用户手点的干净两极」——首次启动时默认值
/// `Dark` 会被初始化改写成 `Phenomenon`（`initializer.rs:51`，底色 #121212），导入流程还会写入
/// 自定义档（`settings/import/view.rs:782`）。旧实现的 `_ => ThemeKind::Light` 分支只看枚举名字
/// 面匹配、不看这个档到底渲染成什么颜色，于是会出现「写进去的目标和当前观感同极」的空转：
/// 钮点了、设置也写了，底色却不动。改以 Appearance 的实际 background 亮度判定，判据与用户眼睛
/// 看到的完全一致；同时保留「现值已是 Light 就回 Dark」的字面兜底，保证两极往返可复原：
/// 亮底 → Dark；暗底且非 Light → Light；暗底且已是 Light → Dark。
///
/// 注意：本函数不承诺「任意第三方暗色档都能一键翻到真正的浅色」。例如存量值是某个渲染成
/// 浅底的自定义档时，会以 `ThemeKind::Light` 覆盖它（原自定义选择被替换）——这是产品口径
/// 「只做明↔暗两极落点」的既有取舍，与改动前一致。
///
/// 这里刻意读 `Appearance::as_ref(app).theme()`（appearance.rs 的 refresh_theme_state 维护的
/// 渲染真值源），而不是再查一遍 `theme_config().theme(kind)`：后者对 `InMemory`（自定义/临时）
/// 主题必然 miss 并回落到 dark 底色（`themes/theme.rs:511` 的 `unwrap_or_else(dark_theme)`），
/// 会把自定义主题的明暗判反。
pub fn theme_toggle_target_off(theme_settings: &ThemeSettings, app: &AppContext) -> ThemeKind {
    use panelui::SingletonEntity as _;

    use crate::appearance::Appearance;

    let active = active_theme_kind(theme_settings, app);
    // Appearance 是真正喂给渲染器的主题源（appearance.rs 的 refresh_theme_state 维护它），
    // 拿它的底色判定，等价于用户肉眼看到的明暗。
    let appearance = Appearance::as_ref(app);
    let bg = appearance.theme().background().into_solid();
    // 阈值 128 与 workspace 侧 is_light_theme 同口径（渐变取中点色后的三通道均值）。
    let is_light = (bg.r as u32 + bg.g as u32 + bg.b as u32) / 3 >= 128;
    if is_light {
        return ThemeKind::Dark;
    }
    // 已经是暗底：只有当前就落在 Light 上（上一轮刚翻过去、用户再点要复原）才回 Dark，
    // 其余暗面/哨兵值一律翻到 Light，保证二次点击能原路回来。
    if matches!(active, ThemeKind::Light) {
        ThemeKind::Dark
    } else {
        ThemeKind::Light
    }
}
