//! Dock visual tree: shadow, glass, specular border, dividers, icons, indicators,
//! and labels. It is built once per configuration; only its elements move per frame.

#[cfg(test)]
#[path = "scene/material_tests.rs"]
mod material_tests;

use std::{cell::Cell, rc::Rc};

use anyhow::Result;
use muelle_config::DockStyle;
use muelle_core::{
    frame::{DockEdge, Frame as DockFrame},
    layout::{ItemKind, Layout, Rect},
    magnify::Magnified,
};
use windows::{
    UI::{
        Color,
        Composition::{
            CompositionBrush, CompositionColorBrush, CompositionColorSpace,
            CompositionRoundedRectangleGeometry, CompositionSpriteShape, CompositionStretch,
            CompositionSurfaceBrush, ContainerVisual, ShapeVisual, SpriteVisual, Visual,
        },
    },
    core::Interface,
};
use windows_numerics::{Vector2, Vector3};

use crate::{
    appearance::{Look, Material},
    gfx::{Gfx, LabelBrush},
};
use muelle_shell::icons::IconImage;

#[derive(Clone, Copy)]
pub struct Theme {
    pub light: bool,
    crystal_a: bool,
    filo: bool,
    /// Blur what is behind the dock; without it the tint is drawn opaque.
    glass: bool,
    tint: Color,
    /// A neutral, static optical coating; no capture, shader or animation loop.
    lens: bool,
    /// Folders and window cards hold text: a clear dock still gets a
    /// panel that keeps it readable.
    panel_tint: Color,
    /// Top of the light that falls on the glass, fading by the middle.
    sheen: u8,
    /// The rim's brightness at its corners and sides (see `GlassSurface`).
    rim: [u8; 4],
    separator: Color,
    shadow: Color,
    indicator: Color,
}

/// Highlights at opposing edges and a quiet centre approximate curved glass.
/// These compositor stops are allocated only when a surface is built.
const LENS_COATING: [(f32, Color); 5] = [
    (0.0, rgba(255, 255, 255, 76)),
    (0.22, rgba(255, 255, 255, 12)),
    (0.48, rgba(255, 255, 255, 0)),
    (0.76, rgba(0, 0, 0, 24)),
    (1.0, rgba(255, 255, 255, 48)),
];

impl Theme {
    /// Without `look.glass` (Windows transparency off, or energy saver on)
    /// every material is solid, as macOS draws it with "Reduce transparency".
    pub fn new(look: Look) -> Self {
        let Look {
            material,
            light,
            glass,
        } = look;
        let pick = |clear: Color, solid: Color| if glass { clear } else { solid };
        let tint = match (material, light) {
            (Material::Standard, true) => pick(rgba(255, 255, 255, 46), rgba(226, 226, 228, 255)),
            (Material::Standard, false) => pick(rgba(28, 28, 30, 82), rgba(44, 44, 46, 255)),
            (Material::Frosted, true) => pick(rgba(250, 251, 253, 104), rgba(236, 238, 242, 255)),
            (Material::Frosted, false) => pick(rgba(34, 38, 46, 144), rgba(40, 44, 52, 255)),
            (Material::Clear, _) => pick(rgba(255, 255, 255, 14), rgba(38, 40, 46, 255)),
            (Material::LiquidGlass, true) => {
                pick(rgba(245, 249, 255, 36), rgba(230, 234, 240, 255))
            }
            (Material::LiquidGlass, false) => pick(rgba(22, 28, 38, 68), rgba(34, 40, 50, 255)),
        };
        let (sheen, rim) = match (material, light) {
            (Material::Standard, _) => (38, [150, 40, 30, 105]),
            (Material::Frosted, true) => (46, [190, 60, 50, 135]),
            (Material::Frosted, false) => (30, [115, 35, 28, 90]),
            // All the light is on the edge, like a lens.
            (Material::Clear, _) => (56, [235, 80, 60, 190]),
            (Material::LiquidGlass, _) if !glass => (0, [100, 30, 25, 70]),
            (Material::LiquidGlass, true) => (76, [245, 95, 25, 220]),
            (Material::LiquidGlass, false) => (60, [220, 70, 20, 185]),
        };
        let panel_tint = match material {
            // Text-bearing panels keep a denser surface than the icon-only
            // dock. Reducing the dock's tint must not wash out popup content.
            Material::Frosted if light => pick(rgba(250, 251, 253, 212), tint),
            Material::Frosted => pick(rgba(30, 34, 42, 212), tint),
            Material::Clear => pick(rgba(24, 24, 28, 150), tint),
            Material::LiquidGlass if light => pick(rgba(245, 249, 255, 208), tint),
            Material::LiquidGlass => pick(rgba(26, 32, 42, 208), tint),
            _ => tint,
        };
        Self {
            light,
            crystal_a: false,
            filo: false,
            glass,
            tint,
            lens: material == Material::LiquidGlass && glass,
            panel_tint,
            sheen,
            rim,
            separator: if light {
                rgba(0, 0, 0, 56)
            } else {
                rgba(255, 255, 255, 64)
            },
            shadow: if light {
                rgba(0, 0, 0, 56)
            } else {
                rgba(0, 0, 0, 96)
            },
            indicator: if light {
                rgba(0, 0, 0, 170)
            } else {
                rgba(255, 255, 255, 215)
            },
        }
    }

    pub(crate) fn for_dock(look: Look, style: DockStyle) -> Self {
        match style {
            DockStyle::Original => Self::new(look),
            DockStyle::A => Self {
                crystal_a: true,
                tint: if look.glass {
                    rgba(22, 36, 35, 87)
                } else {
                    rgba(30, 40, 40, 255)
                },
                sheen: 0,
                rim: [41; 4],
                separator: rgba(255, 255, 255, 71),
                shadow: rgba(0, 0, 0, 255),
                indicator: rgba(255, 255, 255, 230),
                ..Self::new(Look {
                    light: false,
                    material: Material::Standard,
                    ..look
                })
            },
            DockStyle::Filo | DockStyle::Proyectos => {
                let surface = if look.light {
                    rgba(248, 247, 245, 255)
                } else {
                    rgba(20, 21, 25, 255)
                };
                Self {
                    light: look.light,
                    crystal_a: false,
                    filo: true,
                    glass: false,
                    tint: surface,
                    lens: false,
                    panel_tint: surface,
                    sheen: 0,
                    rim: [44; 4],
                    separator: if look.light {
                        rgba(0, 0, 0, 38)
                    } else {
                        rgba(255, 255, 255, 38)
                    },
                    shadow: if look.light {
                        rgba(0, 0, 0, 36)
                    } else {
                        rgba(0, 0, 0, 140)
                    },
                    indicator: filo_accent(),
                }
            }
        }
    }

    fn dock_radius(self, height: f32) -> f32 {
        if self.filo {
            (height * 8.0 / 60.0).round()
        } else if self.crystal_a {
            height * 23.0 / 68.0
        } else {
            height * 0.36
        }
    }

    fn dock_shadow(self) -> (f32, f32, f32) {
        if self.filo {
            (30.0, 10.0, 1.0)
        } else if self.crystal_a {
            (40.0, 14.0, 0.28)
        } else {
            (22.0, 8.0, 1.0)
        }
    }

    fn dock_indicator_y(self, layout: &Layout, scale: f32, size: f32) -> f32 {
        if self.crystal_a
            && let Some(slot) = layout.slots.iter().find(|slot| slot.kind == ItemKind::Icon)
        {
            // In the reference, the bottom of the four-pixel dot sits six
            // pixels past the icon edge. Magnification keeps that edge fixed.
            return (slot.rect.y + slot.rect.height + (6.0 * scale).round()).min(layout.height)
                - size;
        }
        layout.height - size - (2.0 * scale).round()
    }

    pub(crate) fn adjust_dock_layout(self, layout: &mut Layout, scale: f32) {
        if self.crystal_a {
            let height = (38.0 * scale).round().min(layout.height);
            let y = (layout.height - height - (16.0 * scale).round()).max(0.0);
            for slot in &mut layout.slots {
                if slot.kind == ItemKind::Separator {
                    slot.rect.y = y;
                    slot.rect.height = height;
                }
            }
        }
    }

    /// The menu bar: the same material, a little denser so that the clock
    /// and the status items stay readable over any wallpaper.
    pub(crate) fn for_bar(look: Look) -> Self {
        if crate::appearance::is_filo() {
            let tint = if look.light {
                rgba(248, 247, 245, 255)
            } else {
                rgba(20, 21, 25, 255)
            };
            return Self {
                filo: true,
                glass: false,
                lens: false,
                tint,
                panel_tint: tint,
                sheen: 0,
                rim: [38; 4],
                ..Self::new(look)
            };
        }
        let pick = |clear: Color, solid: Color| if look.glass { clear } else { solid };
        let tint = match (look.material, look.light) {
            (Material::Standard, true) => pick(rgba(255, 255, 255, 110), rgba(236, 236, 238, 255)),
            (Material::Standard, false) => pick(rgba(24, 24, 26, 120), rgba(36, 36, 38, 255)),
            (Material::Frosted, true) => pick(rgba(250, 251, 253, 136), rgba(238, 240, 244, 255)),
            (Material::Frosted, false) => pick(rgba(28, 32, 40, 184), rgba(38, 42, 50, 255)),
            (Material::Clear, _) => pick(rgba(0, 0, 0, 38), rgba(30, 32, 38, 255)),
            (Material::LiquidGlass, true) => {
                pick(rgba(245, 249, 255, 112), rgba(236, 240, 246, 255))
            }
            (Material::LiquidGlass, false) => pick(rgba(22, 28, 38, 136), rgba(30, 36, 46, 255)),
        };
        Self {
            tint,
            ..Self::new(look)
        }
    }

    /// Brushes that fill a surface of this theme, bottom first: what is
    /// behind it (with glass), the tint, and an optional lens coating.
    pub(crate) fn fills(&self, gfx: &Gfx) -> Result<Vec<CompositionBrush>> {
        self.fills_on(gfx, DockEdge::Bottom)
    }

    fn fills_on(&self, gfx: &Gfx, edge: DockEdge) -> Result<Vec<CompositionBrush>> {
        let c = &gfx.compositor;
        // Leave room for GlassSurface's sheen too, so building it never grows
        // the buffer after adding the optional coating.
        let mut fills = Vec::with_capacity(4);
        if self.glass {
            fills.push(c.CreateHostBackdropBrush()?.cast()?);
        }
        fills.push(c.CreateColorBrushWithColor(self.tint)?.cast()?);
        if self.lens {
            let coating = c.CreateLinearGradientBrush()?;
            let (start, end) = reflection_axis(edge);
            coating.SetStartPoint(start)?;
            coating.SetEndPoint(end)?;
            let stops = coating.ColorStops()?;
            for (at, color) in LENS_COATING {
                stops.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, color)?)?;
            }
            fills.push(coating.cast()?);
        }
        Ok(fills)
    }

    /// Inside the frame around the icon a dragged app would join.
    fn merge_fill(&self) -> Color {
        if self.light {
            rgba(255, 255, 255, 120)
        } else {
            rgba(255, 255, 255, 46)
        }
    }

    /// Uses the context menu tint with the same rim and sheen as the window picker.
    pub(crate) fn for_popup(light: bool, glass: bool) -> Self {
        let tint = crate::menu::popup_tint(!light, glass);
        Self {
            tint,
            panel_tint: tint,
            ..Self::new(Look {
                material: Material::Standard,
                light,
                glass,
            })
        }
    }

    /// A fixed-size panel using the dock's backdrop, tint, sheen and rim.
    pub fn panel(
        &self,
        gfx: &Gfx,
        size: Vector2,
        radius: f32,
        scale: f32,
    ) -> Result<ContainerVisual> {
        let stroke = scale.max(1.0);
        let panel = Self {
            tint: self.panel_tint,
            ..*self
        };
        let material = GlassSurface::build(gfx, panel, radius, stroke, DockEdge::Bottom)?;
        material.glass.SetSize(size)?;
        material.outline.SetSize(size)?;
        material.rim.SetSize(size)?;
        material
            .rim_geometry
            .SetSize(v2(size.X - stroke, size.Y - stroke))?;
        let root = gfx.compositor.CreateContainerVisual()?;
        root.SetSize(size)?;
        root.Children()?.InsertAtTop(&material.glass)?;
        root.Children()?.InsertAtTop(&material.rim)?;
        Ok(root)
    }
}

/// The material is shared so dock and preview panels follow the same theme
/// and opaque fallback when Windows transparency is disabled.
struct GlassSurface {
    glass: ContainerVisual,
    outline: CompositionRoundedRectangleGeometry,
    rim: ShapeVisual,
    rim_geometry: CompositionRoundedRectangleGeometry,
}

impl GlassSurface {
    fn build(gfx: &Gfx, theme: Theme, radius: f32, stroke: f32, edge: DockEdge) -> Result<Self> {
        let c = &gfx.compositor;
        let glass = c.CreateContainerVisual()?;
        let outline = c.CreateRoundedRectangleGeometry()?;
        outline.SetCornerRadius(v2(radius, radius))?;
        glass.SetClip(&c.CreateGeometricClipWithGeometry(&outline)?)?;

        let mut fills = theme.fills_on(gfx, edge)?;
        if theme.sheen != 0 {
            let sheen = c.CreateLinearGradientBrush()?;
            let (start, end) = reflection_axis(if theme.lens { edge } else { DockEdge::Bottom });
            sheen.SetStartPoint(start)?;
            sheen.SetEndPoint(end)?;
            let stops = sheen.ColorStops()?;
            stops.Append(&c.CreateColorGradientStopWithOffsetAndColor(
                0.0,
                rgba(255, 255, 255, theme.sheen),
            )?)?;
            let falloff = if theme.lens { 0.22 } else { 0.55 };
            stops.Append(
                &c.CreateColorGradientStopWithOffsetAndColor(falloff, rgba(255, 255, 255, 0))?,
            )?;
            fills.push(sheen.cast()?);
        }
        for brush in &fills {
            let fill = c.CreateSpriteVisual()?;
            fill.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
            fill.SetBrush(brush)?;
            glass.Children()?.InsertAtTop(&fill)?;
        }

        let rim_brush = c.CreateLinearGradientBrush()?;
        rim_brush.SetStartPoint(v2(0.0, 0.0))?;
        rim_brush.SetEndPoint(v2(1.0, 1.0))?;
        rim_brush.SetInterpolationSpace(CompositionColorSpace::RgbLinear)?;
        let stops = rim_brush.ColorStops()?;
        let rim_rgb = if theme.filo && theme.light { 0 } else { 255 };
        for (at, alpha) in [0.0, 0.35, 0.65, 1.0].into_iter().zip(theme.rim) {
            stops.Append(&c.CreateColorGradientStopWithOffsetAndColor(
                at,
                rgba(rim_rgb, rim_rgb, rim_rgb, alpha),
            )?)?;
        }
        let rim_geometry = c.CreateRoundedRectangleGeometry()?;
        rim_geometry.SetOffset(v2(stroke / 2.0, stroke / 2.0))?;
        rim_geometry.SetCornerRadius(v2(radius - stroke / 2.0, radius - stroke / 2.0))?;
        let rim_shape = c.CreateSpriteShapeWithGeometry(&rim_geometry)?;
        rim_shape.SetStrokeBrush(&rim_brush)?;
        rim_shape.SetStrokeThickness(stroke)?;
        let rim = c.CreateShapeVisual()?;
        rim.Shapes()?.Append(&rim_shape)?;
        Ok(Self {
            glass,
            outline,
            rim,
            rim_geometry,
        })
    }
}

/// Outline of the icon a dragged app would join in a group.
const MERGE_ACCENT: Color = rgba(80, 150, 255, 230);
/// Indigo accent for the Filo dock style (`#6E74F2`), used when Windows
/// does not report an accent color.
pub(crate) const FILO_ACCENT: Color = rgba(110, 116, 242, 255);

/// The accent color chosen in Windows Settings; indigo when unavailable.
pub(crate) fn filo_accent() -> Color {
    muelle_shell::system::accent_color().map_or(FILO_ACCENT, |[r, g, b]| rgba(r, g, b, 255))
}

/// Filo's running indicator: a long accent pill for the active app, a short
/// neutral one for the other open apps.
struct Pill {
    geometry: CompositionRoundedRectangleGeometry,
    shape: CompositionSpriteShape,
    active: CompositionBrush,
    idle: CompositionBrush,
    focused: bool,
}
impl Pill {
    /// `width`×`height` is the indicator's full (active) box.
    fn set_focused(
        &mut self,
        focused: bool,
        width: f32,
        height: f32,
        scale: f32,
        vertical: bool,
    ) -> Result<()> {
        if self.focused == focused {
            return Ok(());
        }
        self.focused = focused;
        let along = if vertical { height } else { width };
        let length = if focused {
            along
        } else {
            (PILL_IDLE * scale).round().max(2.0).min(along)
        };
        let (w, h) = if vertical { (width, length) } else { (length, height) };
        let offset = v2((width - w) / 2.0, (height - h) / 2.0);
        let radius = w.min(h) / 2.0;
        self.geometry.SetSize(v2(w, h))?;
        self.geometry.SetOffset(offset)?;
        self.geometry.SetCornerRadius(v2(radius, radius))?;
        self.shape
            .SetFillBrush(if focused { &self.active } else { &self.idle })?;
        Ok(())
    }
}
const PILL_ACTIVE: f32 = 16.0;
const PILL_IDLE: f32 = 6.0;

/// 3 px taskbar progress bar drawn along the bottom edge of a dock icon
/// when its app reports progress via `ITaskbarList3` (downloads, file copies).
struct ProgressBar {
    visual: ShapeVisual,
    track: CompositionRoundedRectangleGeometry,
    fill: CompositionRoundedRectangleGeometry,
    fill_brush: CompositionColorBrush,
    progress: crate::overlays::TaskProgress,
}

impl ProgressBar {
    fn color_for(state: crate::overlays::ProgressState) -> Color {
        use crate::overlays::ProgressState;
        match state {
            ProgressState::Normal => filo_accent(),
            ProgressState::Indeterminate => {
                let c = filo_accent();
                rgba(c.R, c.G, c.B, 210)
            }
            ProgressState::Paused => rgba(245, 166, 35, 255),
            ProgressState::Error => rgba(229, 72, 77, 255),
        }
    }

    fn new(gfx: &Gfx, theme: Theme, progress: crate::overlays::TaskProgress) -> Result<Self> {
        let c = &gfx.compositor;
        let visual = c.CreateShapeVisual()?;
        let track = c.CreateRoundedRectangleGeometry()?;
        let track_shape = c.CreateSpriteShapeWithGeometry(&track)?;
        let track_color = if theme.light {
            rgba(0, 0, 0, 72)
        } else {
            rgba(0, 0, 0, 165)
        };
        let track_brush = c.CreateColorBrushWithColor(track_color)?;
        track_shape.SetFillBrush(&track_brush)?;

        let fill = c.CreateRoundedRectangleGeometry()?;
        let fill_shape = c.CreateSpriteShapeWithGeometry(&fill)?;
        let fill_brush = c.CreateColorBrushWithColor(Self::color_for(progress.state))?;
        fill_shape.SetFillBrush(&fill_brush)?;

        let shapes = visual.Shapes()?;
        shapes.Append(&track_shape)?;
        shapes.Append(&fill_shape)?;

        Ok(Self {
            visual,
            track,
            fill,
            fill_brush,
            progress,
        })
    }

    fn update(&mut self, progress: crate::overlays::TaskProgress) -> Result<()> {
        if self.progress.state != progress.state {
            self.fill_brush
                .SetColor(Self::color_for(progress.state))?;
        }
        self.progress = progress;
        Ok(())
    }

    fn place(&self, icon: Rect, scale: f32, opacity: f32, snap: bool) -> Result<()> {
        let fit = |value: f32| if snap { value.round() } else { value };
        let bar_h = (3.0 * scale).round().max(2.0);
        let bar_w = (icon.width * 0.80).round().max(8.0);
        let bar_x = icon.x + (icon.width - bar_w) / 2.0;
        let bar_y = icon.y + icon.height - bar_h - (2.0 * scale).round();
        let r = bar_h / 2.0;

        self.visual.SetSize(v2(fit(bar_w), fit(bar_h)))?;
        self.visual.SetOffset(v3(fit(bar_x), fit(bar_y)))?;
        self.visual.SetOpacity(opacity)?;

        self.track.SetSize(v2(bar_w, bar_h))?;
        self.track.SetCornerRadius(v2(r, r))?;

        let (fill_x, fill_w) = match self.progress.state {
            crate::overlays::ProgressState::Indeterminate => (bar_w * 0.25, bar_w * 0.50),
            _ => (0.0, (bar_w * self.progress.fraction).max(bar_h).min(bar_w)),
        };
        self.fill.SetOffset(v2(fill_x, 0.0))?;
        self.fill.SetSize(v2(fill_w, bar_h))?;
        self.fill.SetCornerRadius(v2(r, r))?;
        Ok(())
    }
}

const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color {
        A: a,
        R: r,
        G: g,
        B: b,
    }
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

/// The highlight follows the dock's depth, even when its long axis is vertical.
fn reflection_axis(edge: DockEdge) -> (Vector2, Vector2) {
    match edge {
        DockEdge::Bottom => (v2(0.0, 0.0), v2(0.0, 1.0)),
        DockEdge::Left => (v2(1.0, 0.0), v2(0.0, 0.0)),
        DockEdge::Right => (v2(0.0, 0.0), v2(1.0, 0.0)),
    }
}

#[derive(Clone, Copy, Default)]
pub struct SlotContent<'a> {
    pub icon: Option<&'a CompositionSurfaceBrush>,
    pub label: Option<&'a LabelBrush>,
    pub running: bool,
    /// App icon shown in the corner of a minimized-window thumbnail.
    pub badge: Option<&'a CompositionSurfaceBrush>,
}

pub struct SceneInput<'a> {
    pub layout: &'a Layout,
    pub contents: &'a [SlotContent<'a>],
    pub theme: Theme,
    pub scale: f32,
    /// Where the resting dock sits in the visual window, and on which edge:
    /// every position the scene draws goes through it.
    pub frame: DockFrame,
    /// Shown above an icon dragged out of the dock.
    pub remove_label: Option<&'a LabelBrush>,
}

/// App badge on a minimized-window thumbnail: side relative to the slot, and
/// how much of it lies inside the slot.
pub const BADGE_SIZE: f32 = 0.42;
pub const BADGE_INSIDE: f32 = 0.85;

/// A native attention request, deliberately without a fabricated unread count.
/// Its vector is allocated on first use and only transformed during animation.
pub(crate) struct AttentionBadge {
    pub(crate) visual: ShapeVisual,
    visible: bool,
}

impl AttentionBadge {
    pub(crate) fn new(gfx: &Gfx, theme: Theme) -> Result<Self> {
        let c = &gfx.compositor;
        let circle = c.CreateEllipseGeometry()?;
        circle.SetCenter(v2(0.5, 0.5))?;
        circle.SetRadius(v2(0.43, 0.43))?;
        let shape = c.CreateSpriteShapeWithGeometry(&circle)?;
        shape.SetFillBrush(&c.CreateColorBrushWithColor(if theme.light {
            rgba(255, 59, 48, 255)
        } else {
            rgba(255, 69, 58, 255)
        })?)?;
        shape.SetStrokeBrush(&c.CreateColorBrushWithColor(if theme.light {
            rgba(255, 255, 255, 245)
        } else {
            rgba(38, 38, 40, 245)
        })?)?;
        shape.SetStrokeThickness(0.12)?;
        let visual = c.CreateShapeVisual()?;
        visual.SetSize(v2(1.0, 1.0))?;
        visual.Shapes()?.Append(&shape)?;
        visual.SetIsVisible(false)?;
        Ok(Self {
            visual,
            visible: false,
        })
    }

    pub(crate) fn set_visible(&mut self, visible: bool) -> Result<()> {
        if self.visible != visible {
            self.visual.SetIsVisible(visible)?;
            self.visible = visible;
        }
        Ok(())
    }

    pub(crate) fn place(&self, icon: Rect, scale: f32, opacity: f32, snap: bool) -> Result<()> {
        if !self.visible {
            return Ok(());
        }
        let rect = attention_rect(icon, scale);
        let fit = |value: f32| if snap { value.round() } else { value };
        self.visual
            .SetScale(Vector3::new(fit(rect.width), fit(rect.height), 1.0))?;
        self.visual.SetOffset(v3(fit(rect.x), fit(rect.y)))?;
        self.visual.SetOpacity(opacity)?;
        Ok(())
    }
}

/// Where an app's own overlay icon goes (issue #65): its unread count or
/// status, at the top right of the dock icon as a macOS badge, a little
/// past its corner so it reads as on top of the icon.
fn overlay_rect(icon: Rect) -> Rect {
    let side = icon.width.min(icon.height) * 0.42;
    Rect {
        x: icon.x + icon.width - side * 0.85,
        y: icon.y - side * 0.15,
        width: side,
        height: side,
    }
}

fn attention_rect(icon: Rect, scale: f32) -> Rect {
    let side = (icon.width * 0.25)
        .clamp(8.0 * scale, 14.0 * scale)
        .min(icon.width.min(icon.height) * 0.45);
    let inset = scale.min((icon.width - side) / 2.0).max(0.0);
    Rect {
        x: icon.x + icon.width - side - inset,
        y: icon.y + inset,
        width: side,
        height: side,
    }
}

#[cfg(test)]
mod attention_tests {
    use super::*;
    use muelle_core::{
        layout::{Metrics, layout},
        magnify::{Magnifier, magnify},
    };

    #[test]
    fn attention_stays_inside_small_magnified_and_high_dpi_icons() {
        for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
            for width in [16.0, 32.0, 48.0, 96.0] {
                let icon = Rect {
                    x: 17.0,
                    y: -32.0,
                    width: width * scale,
                    height: width * scale,
                };
                let overlay = overlay_rect(icon);
                assert!(
                    overlay.width > 0.0 && overlay.x + overlay.width > icon.x + icon.width * 0.8
                );
                assert!(overlay.y <= icon.y && overlay.y + overlay.height > icon.y);
                let badge = attention_rect(icon, scale);
                assert!(badge.x >= icon.x && badge.y >= icon.y);
                assert!(badge.x + badge.width <= icon.x + icon.width);
                assert!(badge.y + badge.height <= icon.y + icon.height);
                assert!(badge.width > 0.0);
            }
        }
    }

    #[test]
    #[ignore = "Requires Windows desktop composition"]
    fn native_app_overlays_keep_their_visual_follow_the_icon_and_go() -> Result<()> {
        use windows::Win32::System::WinRT::{
            CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
            DispatcherQueueOptions,
        };
        let _queue = unsafe {
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })?
        };
        let gfx = Gfx::new()?;
        let scale = 1.25;
        let layout = layout(
            &[ItemKind::Icon, ItemKind::Icon],
            &Metrics::DEFAULT.scaled(scale),
        );
        let contents = [SlotContent::default(); 2];
        let mut scene = Scene::build(
            &gfx,
            &SceneInput {
                layout: &layout,
                contents: &contents,
                theme: Theme::new(Look {
                    material: crate::appearance::Material::Standard,
                    light: true,
                    glass: true,
                }),
                scale,
                frame: DockFrame::new(DockEdge::Bottom, (0.0, 0.0), layout.height),
                remove_label: None,
            },
        )?;
        let root = scene.root.clone();
        // A red dot with an unread count, as Slack sends it.
        let image = Rc::new(IconImage {
            width: 16,
            height: 16,
            bgra: [60u8, 59, 255, 255].repeat(256),
        });
        scene.set_overlays(&gfx, [Some(image.clone()), None].into_iter())?;
        let visual = scene.overlays[0]
            .as_ref()
            .map(|(_, visual)| visual.clone())
            .ok_or_else(|| anyhow::anyhow!("missing overlay"))?;
        assert!(scene.overlays[1].is_none());
        // The same image again keeps its visual.
        scene.set_overlays(&gfx, [Some(image), None].into_iter())?;
        assert!(
            scene.overlays[0]
                .as_ref()
                .is_some_and(|(_, kept)| *kept == visual)
        );
        let state = magnify(
            &layout,
            24.0 * scale,
            1.0,
            &Magnifier {
                range: 144.0 * scale,
                max_scale: 1.6,
            },
        );
        scene.apply(&Frame {
            state: &state,
            hovered: None,
            lifts: &[0.0, 0.0],
            drag: None,
            target: None,
            slide: 0.0,
            snap: true,
        })?;
        let icon = state.rects[0];
        assert!(visual.Size()?.X > 0.0);
        assert!(visual.Offset()?.X > icon.x);
        scene.set_overlays(&gfx, [None, None].into_iter())?;
        assert!(scene.overlays.iter().all(Option::is_none));
        assert!(scene.root == root);
        Ok(())
    }

    #[test]
    #[ignore = "Requires Windows desktop composition; creates no visible window"]
    fn native_attention_badges_reuse_visuals_follow_drag_and_hide_without_rebuilding() -> Result<()>
    {
        use windows::Win32::System::WinRT::{
            CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
            DispatcherQueueOptions,
        };
        let _queue = unsafe {
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })?
        };
        let gfx = Gfx::new()?;
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for (material, light) in crate::appearance::Material::ALL
                .into_iter()
                .flat_map(|material| [(material, false), (material, true)])
            {
                let layout = layout(
                    &[ItemKind::Icon, ItemKind::Icon],
                    &Metrics::DEFAULT.scaled(scale),
                );
                let contents = [SlotContent::default(); 2];
                let mut scene = Scene::build(
                    &gfx,
                    &SceneInput {
                        layout: &layout,
                        contents: &contents,
                        theme: Theme::new(Look {
                            material,
                            light,
                            glass: true,
                        }),
                        scale,
                        frame: DockFrame::new(DockEdge::Bottom, (0.0, 0.0), layout.height),
                        remove_label: None,
                    },
                )?;
                let root = scene.root.clone();
                scene.set_attention(&gfx, [true, false].into_iter())?;
                let visual = scene.attention[0]
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("missing badge"))?
                    .visual
                    .clone();
                scene.set_attention(&gfx, [true, false].into_iter())?;
                assert!(
                    scene.attention[0]
                        .as_ref()
                        .is_some_and(|badge| badge.visual == visual)
                );
                assert!(scene.attention[1].is_none());
                let state = magnify(
                    &layout,
                    24.0 * scale,
                    1.0,
                    &Magnifier {
                        range: 144.0 * scale,
                        max_scale: 1.6,
                    },
                );
                scene.apply(&Frame {
                    state: &state,
                    hovered: None,
                    lifts: &[8.0 * scale, 0.0],
                    drag: Some(Drag {
                        index: 0,
                        center: (80.0 * scale, 20.0 * scale),
                        removing: false,
                        ghost: false,
                    }),
                    target: None,
                    slide: 0.0,
                    snap: false,
                })?;
                assert!(visual.IsVisible()?);
                assert!(visual.Scale()?.X > 0.0);
                scene.set_attention(&gfx, [false, false].into_iter())?;
                assert!(!visual.IsVisible()?);
                assert!(scene.root == root);
            }
        }
        Ok(())
    }
}

/// An icon following the cursor while it is dragged.
#[derive(Clone, Copy)]
pub struct Drag {
    pub index: usize,
    /// Icon center in dock coordinates (along, across the dock).
    pub center: (f32, f32),
    /// Released here, the icon would leave the dock.
    pub removing: bool,
    /// Taken out of a group: a window of its own follows the pointer (see
    /// `group_view::DragGhost`), and the slot only shows, faded, where the
    /// app will land.
    pub ghost: bool,
}

/// Everything that changes from one frame to the next.
pub struct Frame<'a> {
    pub state: &'a Magnified,
    pub hovered: Option<usize>,
    pub lifts: &'a [f32],
    pub drag: Option<Drag>,
    /// The icon the dragged app would join in a group if released now.
    pub target: Option<usize>,
    /// How far the whole dock has slid toward the screen edge (auto-hide),
    /// in pixels.
    pub slide: f32,
    /// Align to whole pixels; only at rest, where sharpness matters.
    pub snap: bool,
}

struct Label {
    visual: SpriteVisual,
    width: f32,
    height: f32,
}

impl Label {
    fn new(c: &windows::UI::Composition::Compositor, brush: &LabelBrush) -> Result<Self> {
        let visual = c.CreateSpriteVisual()?;
        visual.SetSize(v2(brush.width, brush.height))?;
        visual.SetBrush(&brush.brush)?;
        visual.SetIsVisible(false)?;
        Ok(Self {
            visual,
            width: brush.width,
            height: brush.height,
        })
    }
}

pub struct Scene {
    pub root: ContainerVisual,
    dock_layer: ContainerVisual,
    filo_bar: Option<ContainerVisual>,
    frame: DockFrame,
    height: f32,
    stroke: f32,
    label_gap: f32,
    indicator_w: f32,
    indicator_h: f32,
    indicator_y: f32,
    frames: [Visual; 3],
    outline: CompositionRoundedRectangleGeometry,
    rim_geometry: CompositionRoundedRectangleGeometry,
    content: ContainerVisual,
    /// Frame drawn around the icon a dragged app would join.
    merge: ShapeVisual,
    merge_geometry: CompositionRoundedRectangleGeometry,
    merge_stroke: f32,
    /// The slot brought to the front for the current drag, so it passes
    /// over the icons it is dropped on.
    raised: Cell<Option<usize>>,
    slots: Vec<SpriteVisual>,
    badges: Vec<Option<SpriteVisual>>,
    attention: Vec<Option<AttentionBadge>>,
    /// Each app's own overlay icon, from its taskbar button, and the image
    /// it shows (see `overlays`).
    overlays: Vec<Option<(Rc<IconImage>, SpriteVisual)>>,
    /// Each app's taskbar progress bar (3 px rounded bar along bottom of icon).
    progress: Vec<Option<ProgressBar>>,
    attention_theme: Theme,
    scale: f32,
    indicators: Vec<Option<ShapeVisual>>,
    /// Filo only: the pill inside each indicator, resized on focus changes.
    pills: Vec<Option<Pill>>,
    vertical: bool,
    labels: Vec<Option<Label>>,
    remove_label: Option<Label>,
}

impl Scene {
    /// Where the slot is drawn now, along the dock, in dock coordinates.
    pub fn slot_along(&self, index: usize) -> Option<f32> {
        let offset = self.slots.get(index)?.Offset().ok()?;
        let size = self.slots.get(index)?.Size().ok()?;
        // The box's top-left maps from a different dock corner on each edge;
        // its centre maps from its centre on all of them.
        let (along, _) = self
            .frame
            .to_dock(offset.X + size.X / 2.0, offset.Y + size.Y / 2.0);
        let length = if self.frame.edge.is_vertical() {
            size.Y
        } else {
            size.X
        };
        Some(along - length / 2.0)
    }

    pub fn build(gfx: &Gfx, input: &SceneInput<'_>) -> Result<Self> {
        let c = &gfx.compositor;
        let SceneInput {
            layout,
            theme,
            scale,
            frame,
            ..
        } = *input;
        let radius = theme.dock_radius(layout.height);

        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        let dock_layer = c.CreateContainerVisual()?;
        dock_layer.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        root.Children()?.InsertAtTop(&dock_layer)?;
        let layers = dock_layer.Children()?;

        let shadow = c.CreateDropShadow()?;
        let mask = c.CreateNineGridBrush()?;
        mask.SetSource(&gfx.rounded_mask(radius)?)?;
        mask.SetInsets(radius.ceil() + 1.0)?;
        shadow.SetMask(&mask)?;
        let (blur, offset, opacity) = theme.dock_shadow();
        shadow.SetBlurRadius(blur * scale)?;
        shadow.SetOffset(v3(0.0, offset * scale))?;
        shadow.SetColor(theme.shadow)?;
        shadow.SetOpacity(opacity)?;
        let shadow_host = c.CreateSpriteVisual()?;
        shadow_host.SetShadow(&shadow)?;
        layers.InsertAtTop(&shadow_host)?;

        let stroke = scale.max(1.0);
        let GlassSurface {
            glass,
            outline,
            rim,
            rim_geometry,
        } = GlassSurface::build(gfx, theme, radius, stroke, frame.edge)?;
        layers.InsertAtTop(&glass)?;
        layers.InsertAtTop(&rim)?;

        // Children are placed in window coordinates through `frame`.
        let content = c.CreateContainerVisual()?;
        let children = content.Children()?;
        let (indicator_w, indicator_h) = if theme.filo {
            ((PILL_ACTIVE * scale).round(), (2.5 * scale).round().max(2.0))
        } else {
            let dot_size = (4.0 * scale).round();
            (dot_size, dot_size)
        };
        let (ind_vis_w, ind_vis_h) = if frame.edge.is_vertical() {
            (indicator_h, indicator_w)
        } else {
            (indicator_w, indicator_h)
        };
        let indicator_geom: windows::UI::Composition::CompositionGeometry = if theme.filo {
            let bar = c.CreateRoundedRectangleGeometry()?;
            bar.SetSize(v2(ind_vis_w, ind_vis_h))?;
            let r = (ind_vis_w.min(ind_vis_h)) / 2.0;
            bar.SetCornerRadius(v2(r, r))?;
            bar.cast()?
        } else {
            let dot = c.CreateEllipseGeometry()?;
            dot.SetCenter(v2(ind_vis_w / 2.0, ind_vis_h / 2.0))?;
            dot.SetRadius(v2(ind_vis_w / 2.0, ind_vis_h / 2.0))?;
            dot.cast()?
        };
        let dot_brush = c.CreateColorBrushWithColor(theme.indicator)?;

        // Below the icons: it frames the one under the dragged app.
        let merge_stroke = (2.0 * scale).max(1.0);
        let merge_geometry = c.CreateRoundedRectangleGeometry()?;
        merge_geometry.SetOffset(v2(merge_stroke / 2.0, merge_stroke / 2.0))?;
        let merge_shape = c.CreateSpriteShapeWithGeometry(&merge_geometry)?;
        merge_shape.SetFillBrush(&c.CreateColorBrushWithColor(theme.merge_fill())?)?;
        merge_shape.SetStrokeBrush(&c.CreateColorBrushWithColor(MERGE_ACCENT)?)?;
        merge_shape.SetStrokeThickness(merge_stroke)?;
        let merge = c.CreateShapeVisual()?;
        merge.Shapes()?.Append(&merge_shape)?;
        merge.SetIsVisible(false)?;
        children.InsertAtTop(&merge)?;

        let mut slots = Vec::with_capacity(layout.slots.len());
        let mut badges = Vec::with_capacity(layout.slots.len());
        let mut indicators = Vec::with_capacity(layout.slots.len());
        let mut pills: Vec<Option<Pill>> = Vec::with_capacity(layout.slots.len());
        let idle_color = if theme.light {
            rgba(0, 0, 0, 120)
        } else {
            rgba(255, 255, 255, 140)
        };
        let active_brush: CompositionBrush = c.CreateColorBrushWithColor(theme.indicator)?.cast()?;
        let idle_brush: CompositionBrush = c.CreateColorBrushWithColor(idle_color)?.cast()?;
        let mut labels = Vec::with_capacity(layout.slots.len());
        for (slot, item) in layout.slots.iter().zip(input.contents) {
            let visual = c.CreateSpriteVisual()?;
            match (slot.kind, item.icon) {
                (ItemKind::Separator, _) => {
                    visual.SetBrush(&c.CreateColorBrushWithColor(theme.separator)?)?;
                }
                (ItemKind::Icon, Some(icon)) => visual.SetBrush(icon)?,
                (ItemKind::Icon, None) => {}
            }
            children.InsertAtTop(&visual)?;
            slots.push(visual);
            badges.push(match item.badge {
                Some(brush) => {
                    let badge = c.CreateSpriteVisual()?;
                    badge.SetBrush(brush)?;
                    children.InsertAtTop(&badge)?;
                    Some(badge)
                }
                None => None,
            });

            if item.running && theme.filo {
                let geometry = c.CreateRoundedRectangleGeometry()?;
                let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
                let visual = c.CreateShapeVisual()?;
                visual.SetSize(v2(ind_vis_w, ind_vis_h))?;
                visual.Shapes()?.Append(&shape)?;
                children.InsertAtTop(&visual)?;
                let mut pill = Pill {
                    geometry,
                    shape,
                    active: active_brush.clone(),
                    idle: idle_brush.clone(),
                    focused: true,
                };
                pill.set_focused(false, ind_vis_w, ind_vis_h, scale, frame.edge.is_vertical())?;
                indicators.push(Some(visual));
                pills.push(Some(pill));
            } else if item.running {
                let shape = c.CreateSpriteShapeWithGeometry(&indicator_geom)?;
                shape.SetFillBrush(&dot_brush)?;
                let visual = c.CreateShapeVisual()?;
                visual.SetSize(v2(ind_vis_w, ind_vis_h))?;
                visual.Shapes()?.Append(&shape)?;
                children.InsertAtTop(&visual)?;
                indicators.push(Some(visual));
                pills.push(None);
            } else {
                indicators.push(None);
                pills.push(None);
            }

            labels.push(item.label.map(|label| Label::new(c, label)).transpose()?);
        }

        let remove_label = input
            .remove_label
            .map(|label| Label::new(c, label))
            .transpose()?;
        for label in labels.iter().flatten().chain(&remove_label) {
            children.InsertAtTop(&label.visual)?;
        }
        layers.InsertAtTop(&content)?;

        let filo_bar = if theme.filo {
            let bar_w = (120.0 * scale).round();
            let bar_h = (5.0 * scale).round().max(4.0);
            let bar_rect = frame.rect(Rect {
                x: (layout.width - bar_w) / 2.0,
                y: layout.height + (1.0 * scale).round(),
                width: bar_w,
                height: bar_h,
            });
            let bar = c.CreateContainerVisual()?;
            bar.SetSize(v2(bar_rect.width, bar_rect.height))?;
            bar.SetOffset(v3(bar_rect.x.round(), bar_rect.y.round()))?;
            bar.SetOpacity(0.0)?;
            bar.SetIsVisible(false)?;

            let track_geom = c.CreateRoundedRectangleGeometry()?;
            track_geom.SetSize(v2(bar_rect.width, bar_rect.height))?;
            let tr = bar_rect.width.min(bar_rect.height) / 2.0;
            track_geom.SetCornerRadius(v2(tr, tr))?;
            let track_shape = c.CreateSpriteShapeWithGeometry(&track_geom)?;
            let track_color = if theme.light {
                rgba(27, 28, 31, 64)
            } else {
                rgba(233, 233, 236, 56)
            };
            track_shape.SetFillBrush(&c.CreateColorBrushWithColor(track_color)?)?;
            let track_vis = c.CreateShapeVisual()?;
            track_vis.SetSize(v2(bar_rect.width, bar_rect.height))?;
            track_vis.Shapes()?.Append(&track_shape)?;
            bar.Children()?.InsertAtTop(&track_vis)?;

            let notch_len = (22.0 * scale).round();
            let notch_thick = (2.5 * scale).round().max(2.0);
            let (nw, nh) = if frame.edge.is_vertical() {
                (notch_thick, notch_len)
            } else {
                (notch_len, notch_thick)
            };
            let notch_geom = c.CreateRoundedRectangleGeometry()?;
            notch_geom.SetSize(v2(nw, nh))?;
            let nr = nw.min(nh) / 2.0;
            notch_geom.SetCornerRadius(v2(nr, nr))?;
            let notch_shape = c.CreateSpriteShapeWithGeometry(&notch_geom)?;
            notch_shape.SetFillBrush(&c.CreateColorBrushWithColor(theme.indicator)?)?;
            let notch_vis = c.CreateShapeVisual()?;
            notch_vis.SetSize(v2(nw, nh))?;
            notch_vis.SetOffset(v3(
                ((bar_rect.width - nw) / 2.0).round(),
                ((bar_rect.height - nh) / 2.0).round(),
            ))?;
            notch_vis.Shapes()?.Append(&notch_shape)?;
            bar.Children()?.InsertAtTop(&notch_vis)?;

            root.Children()?.InsertAtTop(&bar)?;
            Some(bar)
        } else {
            None
        };

        Ok(Self {
            root,
            dock_layer,
            filo_bar,
            frame,
            height: layout.height,
            stroke,
            label_gap: 8.0 * scale,
            indicator_w,
            indicator_h,
            indicator_y: theme.dock_indicator_y(layout, scale, indicator_h),
            frames: [shadow_host.cast()?, glass.cast()?, rim.cast()?],
            outline,
            rim_geometry,
            content,
            merge,
            merge_geometry,
            merge_stroke,
            raised: Cell::new(None),
            slots,
            badges,
            attention: (0..layout.slots.len()).map(|_| None).collect(),
            overlays: (0..layout.slots.len()).map(|_| None).collect(),
            progress: (0..layout.slots.len()).map(|_| None).collect(),
            attention_theme: theme,
            scale,
            indicators,
            pills,
            vertical: frame.edge.is_vertical(),
            labels,
            remove_label,
        })
    }

    /// Marks which slots hold the active app: Filo draws its indicator as a
    /// long accent pill there and a short neutral one elsewhere.
    pub fn set_focused(&mut self, focused: &[bool]) -> Result<()> {
        let (w, h) = if self.vertical {
            (self.indicator_h, self.indicator_w)
        } else {
            (self.indicator_w, self.indicator_h)
        };
        for (pill, &on) in self.pills.iter_mut().zip(focused) {
            if let Some(pill) = pill {
                pill.set_focused(on, w, h, self.scale, self.vertical)?;
            }
        }
        Ok(())
    }

    /// Changes only badge visuals: notifications never rebuild the layout or
    /// close an open window picker. Repeated events reuse the same visual.
    /// Shows each app's own overlay icon, as its taskbar button would. Only
    /// these visuals change; an unchanged image keeps its visual.
    pub fn set_overlays(
        &mut self,
        gfx: &Gfx,
        images: impl Iterator<Item = Option<Rc<IconImage>>>,
    ) -> Result<()> {
        for (slot, image) in self.overlays.iter_mut().zip(images) {
            let same = match (slot.as_ref(), image.as_ref()) {
                (Some((old, _)), Some(new)) => Rc::ptr_eq(old, new),
                (None, None) => true,
                _ => false,
            };
            if same {
                continue;
            }
            if let Some((_, visual)) = slot.take() {
                self.content.Children()?.Remove(&visual)?;
            }
            if let Some(image) = image {
                let c = &gfx.compositor;
                let brush = c.CreateSurfaceBrushWithSurface(&gfx.image_surface(&image)?)?;
                brush.SetStretch(CompositionStretch::Uniform)?;
                let visual = c.CreateSpriteVisual()?;
                visual.SetBrush(&brush)?;
                self.content.Children()?.InsertAtTop(&visual)?;
                *slot = Some((image, visual));
            }
        }
        Ok(())
    }

    pub fn set_progress(
        &mut self,
        gfx: &Gfx,
        items: impl Iterator<Item = Option<crate::overlays::TaskProgress>>,
    ) -> Result<()> {
        for (slot, next) in self.progress.iter_mut().zip(items) {
            match (slot.as_mut(), next) {
                (Some(bar), Some(progress)) => {
                    bar.update(progress)?;
                }
                (None, Some(progress)) => {
                    let bar = ProgressBar::new(gfx, self.attention_theme, progress)?;
                    self.content.Children()?.InsertAtTop(&bar.visual)?;
                    *slot = Some(bar);
                }
                (Some(_), None) => {
                    if let Some(bar) = slot.take() {
                        self.content.Children()?.Remove(&bar.visual)?;
                    }
                }
                (None, None) => {}
            }
        }
        Ok(())
    }

    pub fn set_attention(&mut self, gfx: &Gfx, pending: impl Iterator<Item = bool>) -> Result<()> {
        for (notice, on) in self.attention.iter_mut().zip(pending) {
            if on && notice.is_none() {
                let badge = AttentionBadge::new(gfx, self.attention_theme)?;
                self.content.Children()?.InsertAtTop(&badge.visual)?;
                *notice = Some(badge);
            }
            if let Some(badge) = notice {
                badge.set_visible(on)?;
            }
        }
        Ok(())
    }

    /// - `lifts`: how far each slot rises above its resting position (bounce).
    /// - `snap`: whether to align to pixels. Used at rest for sharpness; fractional
    ///   positions are retained during movement for smooth animation.
    pub fn apply(&self, frame: &Frame<'_>) -> Result<()> {
        let Frame {
            state,
            hovered,
            lifts,
            drag,
            target,
            slide,
            snap,
        } = *frame;
        let fit = |value: f32| if snap { value.round() } else { value };
        let place = |rect: Rect| self.frame.rect(rect);
        let (slide_x, slide_y) = self.frame.outward(slide);
        self.dock_layer.SetOffset(v3(slide_x, slide_y))?;
        if let Some(bar) = &self.filo_bar {
            let hidden_t = (slide / self.height.max(1.0)).clamp(0.0, 1.0);
            let bar_opacity = ((hidden_t - 0.45) / 0.45).clamp(0.0, 1.0);
            bar.SetOpacity(bar_opacity)?;
            bar.SetIsVisible(bar_opacity > 0.01)?;
        }
        self.raise(drag.map(|drag| drag.index))?;
        self.place_merge(target.and_then(|index| {
            Some((
                *state.rects.get(index)?,
                lifts.get(index).copied().unwrap_or(0.0),
            ))
        }))?;

        let plate = place(Rect {
            x: fit(state.left),
            y: 0.0,
            width: fit(state.right - state.left),
            height: self.height,
        });
        let size = v2(plate.width, plate.height);
        let offset = v3(plate.x, plate.y);
        for frame in &self.frames {
            frame.SetSize(size)?;
            frame.SetOffset(offset)?;
        }
        self.outline.SetSize(size)?;
        self.rim_geometry
            .SetSize(v2(size.X - self.stroke, size.Y - self.stroke))?;

        for (index, rect) in state.rects.iter().enumerate() {
            let Rect {
                x,
                y,
                width,
                height,
            } = *rect;
            let dragged = drag.filter(|drag| drag.index == index);
            let hover_lift = if self.attention_theme.filo && hovered == Some(index) && drag.is_none()
            {
                (3.0 * self.scale).round()
            } else {
                0.0
            };
            let (x, y) = match dragged.filter(|drag| !drag.ghost) {
                Some(drag) => (drag.center.0 - width / 2.0, drag.center.1 - height / 2.0),
                None => (x, y - lifts.get(index).copied().unwrap_or(0.0) - hover_lift),
            };
            // In dock coordinates up to here; from here on, in the window.
            let dot = place(Rect {
                x: x + (width - self.indicator_w) / 2.0,
                y: self.indicator_y,
                width: self.indicator_w,
                height: self.indicator_h,
            });
            let Rect {
                x,
                y,
                width,
                height,
            } = place(Rect {
                x,
                y,
                width,
                height,
            });

            if let Some(visual) = self.slots.get(index) {
                visual.SetOffset(v3(fit(x), fit(y)))?;
                visual.SetSize(v2(fit(width), fit(height)))?;
                let opacity = match dragged {
                    Some(drag) if drag.removing => 0.55,
                    Some(drag) if drag.ghost => 0.35,
                    _ => 1.0,
                };
                visual.SetOpacity(opacity)?;
            }
            if let Some(Some(badge)) = self.badges.get(index) {
                let side = width * BADGE_SIZE;
                badge.SetSize(v2(fit(side), fit(side)))?;
                badge.SetOffset(v3(
                    fit(x + width - side * BADGE_INSIDE),
                    fit(y + height - side * BADGE_INSIDE),
                ))?;
            }
            if let Some(Some((_, overlay))) = self.overlays.get(index) {
                let badge = overlay_rect(Rect {
                    x,
                    y,
                    width,
                    height,
                });
                overlay.SetSize(v2(fit(badge.width), fit(badge.height)))?;
                overlay.SetOffset(v3(fit(badge.x), fit(badge.y)))?;
                overlay.SetOpacity(if dragged.is_some_and(|drag| drag.ghost) {
                    0.35
                } else if dragged.is_some_and(|drag| drag.removing) {
                    0.55
                } else {
                    1.0
                })?;
            }
            if let Some(Some(bar)) = self.progress.get(index) {
                bar.place(
                    Rect {
                        x,
                        y,
                        width,
                        height,
                    },
                    self.scale,
                    if dragged.is_some_and(|drag| drag.ghost) {
                        0.35
                    } else if dragged.is_some_and(|drag| drag.removing) {
                        0.55
                    } else {
                        1.0
                    },
                    snap,
                )?;
            }
            if let Some(Some(notice)) = self.attention.get(index) {
                notice.place(
                    Rect {
                        x,
                        y,
                        width,
                        height,
                    },
                    self.scale,
                    if dragged.is_some_and(|drag| drag.ghost) {
                        0.35
                    } else if dragged.is_some_and(|drag| drag.removing) {
                        0.55
                    } else {
                        1.0
                    },
                    snap,
                )?;
            }
            if let Some(Some(indicator)) = self.indicators.get(index) {
                indicator.SetIsVisible(dragged.is_none())?;
                indicator.SetOffset(v3(fit(dot.x), fit(dot.y)))?;
            }
            if let Some(Some(label)) = self.labels.get(index) {
                let shown = hovered == Some(index) && drag.is_none();
                label.visual.SetIsVisible(shown)?;
                if shown {
                    self.place_label(
                        label,
                        Rect {
                            x,
                            y,
                            width,
                            height,
                        },
                    )?;
                }
            }
            if let (Some(label), Some(drag)) = (&self.remove_label, dragged) {
                label.visual.SetIsVisible(drag.removing)?;
                if drag.removing {
                    self.place_label(
                        label,
                        Rect {
                            x,
                            y,
                            width,
                            height,
                        },
                    )?;
                }
            }
        }
        if drag.is_none()
            && let Some(label) = &self.remove_label
        {
            label.visual.SetIsVisible(false)?;
        }
        Ok(())
    }

    /// Brings the dragged slot above the others, once per drag (the scene
    /// is rebuilt whenever the order changes).
    fn raise(&self, index: Option<usize>) -> Result<()> {
        if index.is_none() || self.raised.get() == index {
            return Ok(());
        }
        if let Some(visual) = index.and_then(|index| self.slots.get(index)) {
            let children = self.content.Children()?;
            children.Remove(visual)?;
            children.InsertAtTop(visual)?;
            if let Some(Some(badge)) = index.and_then(|index| self.badges.get(index)) {
                children.Remove(badge)?;
                children.InsertAtTop(badge)?;
            }
            if let Some(Some(badge)) = index.and_then(|index| self.attention.get(index)) {
                children.Remove(&badge.visual)?;
                children.InsertAtTop(&badge.visual)?;
            }
            if let Some(Some((_, overlay))) = index.and_then(|index| self.overlays.get(index)) {
                children.Remove(overlay)?;
                children.InsertAtTop(overlay)?;
            }
            if let Some(Some(bar)) = index.and_then(|index| self.progress.get(index)) {
                children.Remove(&bar.visual)?;
                children.InsertAtTop(&bar.visual)?;
            }
        }
        self.raised.set(index);
        Ok(())
    }

    /// Frames `target` (its rectangle and how far it is lifted), or hides
    /// the frame.
    fn place_merge(&self, target: Option<(Rect, f32)>) -> Result<()> {
        let Some((rect, lift)) = target else {
            self.merge.SetIsVisible(false)?;
            return Ok(());
        };
        let rect = self.frame.rect(Rect {
            y: rect.y - lift,
            ..rect
        });
        let pad = (rect.width * 0.1).round();
        let size = v2(rect.width + 2.0 * pad, rect.height + 2.0 * pad);
        self.merge.SetOffset(v3(rect.x - pad, rect.y - pad))?;
        self.merge.SetSize(size)?;
        self.merge_geometry
            .SetSize(v2(size.X - self.merge_stroke, size.Y - self.merge_stroke))?;
        let radius = size.X * 0.26;
        self.merge_geometry.SetCornerRadius(v2(radius, radius))?;
        self.merge.SetIsVisible(true)?;
        Ok(())
    }

    /// Beside the icon, on the side away from the screen edge: above it on
    /// a bottom dock, to its right on a left dock, to its left on a right one.
    fn place_label(&self, label: &Label, icon: Rect) -> Result<()> {
        let Rect {
            x,
            y,
            width,
            height,
        } = icon;
        let middle = y + (height - label.height) / 2.0;
        let (left, top) = match self.frame.edge {
            DockEdge::Bottom => (
                x + (width - label.width) / 2.0,
                y - self.label_gap - label.height,
            ),
            DockEdge::Left => (x + width + self.label_gap, middle),
            DockEdge::Right => (x - self.label_gap - label.width, middle),
        };
        label.visual.SetOffset(v3(left.round(), top.round()))?;
        Ok(())
    }
}
