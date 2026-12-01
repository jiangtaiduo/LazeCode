//! Shared imports for the settings submodules.

pub(super) use egui::{
    Align2, FontId, Pos2, Rect, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2,
};
pub(super) use lazecode_core::{AppModel, Language, ThemeMode, ThemeSkin, UiScheme};

pub(super) use crate::icons::{paint as paint_icon, Icon};
pub(super) use crate::runtime::UiRuntime;
pub(super) use crate::theme::Theme;
pub(super) use crate::widgets::{
    checkbox, icon_button, input_frame, kbd, primary_button, secondary_button,
    secondary_button_enabled, text_clipped, text_width,
};
