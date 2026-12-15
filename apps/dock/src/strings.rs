//! User-facing dock text. The language follows
//! the Windows display language unless the user overrides it in Settings.
//! `&` marks the menu access key.

use std::sync::atomic::{AtomicU8, Ordering};

use muelle_config::Language;
use muelle_shell::system::{UiLanguage, ui_language};

mod ar;
mod bn;
mod en;
mod es;
mod fr;
mod hi;
mod pt;
mod zh;

pub struct Strings {
    pub open: &'static str,
    pub new_window: &'static str,
    pub keep_in_dock: &'static str,
    pub show_in_explorer: &'static str,
    pub quit_app: &'static str,
    pub end_task: &'static str,
    pub end_task_failed: &'static str,
    pub empty_bin: &'static str,
    pub turn_hiding_on: &'static str,
    pub turn_hiding_off: &'static str,
    pub quit_dock: &'static str,
    pub start: &'static str,
    pub remove: &'static str,
    pub close_window: &'static str,
    pub ungroup: &'static str,
    pub settings: &'static str,
    pub run_as_admin: &'static str,
    pub show_desktop: &'static str,
    pub task_manager: &'static str,
    pub taskbar_settings: &'static str,
    pub sound_settings: &'static str,
    pub usage_title: &'static str,
    pub usage_refresh: &'static str,
    pub usage_refreshing: &'static str,
    pub usage_sign_in: &'static str,
    pub usage_claude_sign_in: &'static str,
    pub usage_unavailable: &'static str,
    pub usage_loading: &'static str,
    pub usage_stale: &'static str,
    pub usage_resets: &'static str,
    pub usage_updated: &'static str,
    pub usage_used: &'static str,
    /// `{name}` is the provider.
    pub usage_almost_out: &'static str,
    /// The alert's long phrases: `{time}` is HH:MM, `{day}` a short weekday.
    pub usage_back_today_long: &'static str,
    pub usage_back_tomorrow_long: &'static str,
    pub usage_back_day_long: &'static str,
    /// The short return phrase, drawn as a prefix and a date/time.
    pub usage_back: &'static str,
    pub usage_back_today: &'static str,
    pub usage_back_tomorrow: &'static str,
    pub usage_back_day: &'static str,
    pub usage_weekly: &'static str,
    /// Monday first.
    pub weekdays_short: [&'static str; 7],
    pub media_title: &'static str,
    pub media_no_output: &'static str,
    pub media_no_progress: &'static str,
    pub folder_empty: &'static str,
    pub folder_unavailable: &'static str,
    pub change_folder: &'static str,
    pub remove_from_dock: &'static str,
    pub shell_operation_failed: &'static str,
    pub keyboard_settings: &'static str,
    pub keyboard: &'static str,
    pub jump_pinned: &'static str,
    pub jump_frequent: &'static str,
    pub jump_recent: &'static str,
    pub jump_tasks: &'static str,
}

pub fn bluetooth_devices(
    language: Language,
) -> (&'static str, &'static str, &'static str, &'static str) {
    match language {
        Language::Es => (
            "Dispositivos Bluetooth",
            "Sin conectar",
            "Conectado",
            "Mando DualSense",
        ),
        Language::Fr => (
            "Appareils Bluetooth",
            "Non connecté",
            "Connecté",
            "Manette DualSense",
        ),
        Language::Pt => (
            "Dispositivos Bluetooth",
            "Desconectado",
            "Conectado",
            "Comando DualSense",
        ),
        Language::Zh => ("蓝牙设备", "未连接", "已连接", "DualSense 手柄"),
        Language::Hi => ("ब्लूटूथ डिवाइस", "कनेक्ट नहीं है", "कनेक्ट है", "DualSense कंट्रोलर"),
        Language::Ar => ("أجهزة Bluetooth", "غير متصل", "متصل", "وحدة تحكم DualSense"),
        Language::Bn => ("ব্লুটুথ ডিভাইস", "সংযুক্ত নয়", "সংযুক্ত", "DualSense কন্ট্রোলার"),
        Language::Auto | Language::En => (
            "Bluetooth devices",
            "Disconnected",
            "Connected",
            "DualSense controller",
        ),
    }
}

/// 0 = not chosen yet (follow Windows). Nonzero values identify static catalogs.
static LANGUAGE: AtomicU8 = AtomicU8::new(0);

pub fn set_language(language: Language) {
    let chosen = match language {
        Language::Auto => ui_language(),
        Language::Es => UiLanguage::Spanish,
        Language::En => UiLanguage::English,
        Language::Fr => UiLanguage::French,
        Language::Zh => UiLanguage::Chinese,
        Language::Hi => UiLanguage::Hindi,
        Language::Ar => UiLanguage::Arabic,
        Language::Bn => UiLanguage::Bengali,
        Language::Pt => UiLanguage::Portuguese,
    };
    let stored = match chosen {
        UiLanguage::Spanish => 1,
        UiLanguage::English => 2,
        UiLanguage::French => 3,
        UiLanguage::Chinese => 4,
        UiLanguage::Hindi => 5,
        UiLanguage::Arabic => 6,
        UiLanguage::Bengali => 7,
        UiLanguage::Portuguese => 8,
    };
    LANGUAGE.store(stored, Ordering::Relaxed);
}

fn chosen_language() -> u8 {
    let language = LANGUAGE.load(Ordering::Relaxed);
    if language == 0 {
        set_language(Language::Auto);
        LANGUAGE.load(Ordering::Relaxed)
    } else {
        language
    }
}

pub fn text() -> &'static Strings {
    match chosen_language() {
        1 => &es::TEXT,
        3 => &fr::TEXT,
        4 => &zh::TEXT,
        5 => &hi::TEXT,
        6 => &ar::TEXT,
        7 => &bn::TEXT,
        8 => &pt::TEXT,
        _ => &en::TEXT,
    }
}

/// The catalog for one language, so tests do not depend on the global choice.
#[cfg(test)]
pub(crate) fn text_in(language: Language) -> &'static Strings {
    match language {
        Language::Es => &es::TEXT,
        _ => &en::TEXT,
    }
}

pub(crate) struct WeatherText {
    pub conditions: [&'static str; 6],
    pub high: &'static str,
    pub low: &'static str,
}

pub(crate) fn weather(language: Language) -> &'static WeatherText {
    if language == Language::Es {
        &es::WEATHER
    } else {
        &en::WEATHER
    }
}

/// The language the text is in, never `Auto`. Part of the menu bar's
/// rendered-content key.
pub fn language() -> Language {
    match chosen_language() {
        1 => Language::Es,
        3 => Language::Fr,
        4 => Language::Zh,
        5 => Language::Hi,
        6 => Language::Ar,
        7 => Language::Bn,
        8 => Language::Pt,
        _ => Language::En,
    }
}
