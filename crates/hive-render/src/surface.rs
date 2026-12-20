//! The decisions about the surface that need no GPU, so they can be tested.

use wgpu::TextureFormat;

/// The surface format to configure and the format its views are drawn in.
///
/// The two are the same when the surface offers an sRGB format (desktop). When
/// it only offers plain formats (web canvases), the surface keeps the first one
/// with an sRGB form and the second value is that form: the caller lists it in
/// the configuration's `view_formats` and draws through a view of it.
///
/// Choice, in order:
/// 1. the first offered format that is sRGB, viewed as itself;
/// 2. the first offered format that has an sRGB form, viewed as that form;
/// 3. with only formats that have none (float formats), the first one as is.
///
/// Returns `None` for an empty list: the adapter cannot draw to the surface.
pub fn surface_formats(offered: &[TextureFormat]) -> Option<(TextureFormat, TextureFormat)> {
    if let Some(&srgb) = offered.iter().find(|f| f.has_srgb_suffix()) {
        return Some((srgb, srgb));
    }
    if let Some(&plain) = offered.iter().find(|f| f.add_srgb_suffix() != **f) {
        return Some((plain, plain.add_srgb_suffix()));
    }
    offered.first().map(|&first| (first, first))
}

/// The `view_formats` of a surface configuration: every form the frame is
/// drawn through that is not the surface's own format.
///
/// `view_format` is the sRGB view of the 3D passes ([`surface_formats`]'s second
/// value), `ui_format` the view of the egui pass: the plain form of
/// `view_format`, or `view_format` itself when the surface cannot be viewed as
/// plain. On desktop `format` is already sRGB, so the list holds the plain
/// form; on the web `format` is plain, so it holds the sRGB form; with the
/// fallback it holds nothing extra.
pub(crate) fn surface_view_formats(
    format: TextureFormat,
    view_format: TextureFormat,
    ui_format: TextureFormat,
) -> Vec<TextureFormat> {
    let mut formats = Vec::new();
    for wanted in [view_format, ui_format] {
        if wanted != format && !formats.contains(&wanted) {
            formats.push(wanted);
        }
    }
    formats
}

/// The size to configure a surface with, or `None` when it must stay
/// unconfigured.
///
/// A zero width or height gives `None` (wgpu panics when configuring one; a
/// minimized window reports it). Larger sizes are clamped to `max`, the
/// device's `max_texture_dimension_2d`, since a surface is a texture.
pub fn clamp_size(width: u32, height: u32, max: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 {
        None
    } else {
        Some((width.min(max), height.min(max)))
    }
}

/// What `wgpu::CurrentSurfaceTexture` said, without the texture, so
/// [`surface_action`] can be tested without a GPU. Variants mirror wgpu's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // each variant is documented by wgpu's variant of the same name
pub enum SurfaceStatus {
    Success,
    Suboptimal,
    Timeout,
    Occluded,
    Outdated,
    Lost,
    Validation,
}

/// What [`Renderer::render`](crate::Renderer::render) does about a
/// [`SurfaceStatus`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceAction {
    /// Draw and present.
    Draw,
    /// Draw and present, then configure the surface again (it no longer matches
    /// the window, but the texture is usable).
    DrawThenReconfigure,
    /// Draw nothing; try again next frame.
    Skip,
    /// Draw nothing, and tell the caller the window is not visible.
    SkipOccluded,
    /// Configure the surface again, draw nothing this frame.
    ReconfigureAndSkip,
    /// Create the surface again from the window, configure it, draw nothing
    /// this frame.
    RecreateAndSkip,
    /// Log a warning, draw nothing this frame.
    LogAndSkip,
}

/// Maps the surface's answer to what to do, following the advice in wgpu's
/// documentation of each `CurrentSurfaceTexture` variant.
pub fn surface_action(status: SurfaceStatus) -> SurfaceAction {
    match status {
        SurfaceStatus::Success => SurfaceAction::Draw,
        SurfaceStatus::Suboptimal => SurfaceAction::DrawThenReconfigure,
        SurfaceStatus::Timeout => SurfaceAction::Skip,
        SurfaceStatus::Occluded => SurfaceAction::SkipOccluded,
        SurfaceStatus::Outdated => SurfaceAction::ReconfigureAndSkip,
        SurfaceStatus::Lost => SurfaceAction::RecreateAndSkip,
        SurfaceStatus::Validation => SurfaceAction::LogAndSkip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb, Rgba16Float};

    #[test]
    fn an_offered_srgb_format_is_used_as_itself() {
        let expected = Some((Bgra8UnormSrgb, Bgra8UnormSrgb));
        assert_eq!(surface_formats(&[Bgra8UnormSrgb, Bgra8Unorm]), expected);
        assert_eq!(surface_formats(&[Bgra8Unorm, Bgra8UnormSrgb]), expected);
    }

    #[test]
    fn plain_formats_are_viewed_as_their_srgb_form() {
        assert_eq!(
            surface_formats(&[Bgra8Unorm]),
            Some((Bgra8Unorm, Bgra8UnormSrgb))
        );
        assert_eq!(
            surface_formats(&[Rgba8Unorm]),
            Some((Rgba8Unorm, Rgba8UnormSrgb))
        );
    }

    #[test]
    fn a_float_format_is_skipped_when_a_plain_one_is_offered() {
        assert_eq!(
            surface_formats(&[Rgba16Float, Bgra8Unorm]),
            Some((Bgra8Unorm, Bgra8UnormSrgb))
        );
    }

    #[test]
    fn only_float_formats_keep_the_first_as_is() {
        assert_eq!(
            surface_formats(&[Rgba16Float]),
            Some((Rgba16Float, Rgba16Float))
        );
    }

    #[test]
    fn no_formats_give_none() {
        assert_eq!(surface_formats(&[]), None);
    }

    #[test]
    fn a_desktop_surface_lists_its_plain_form() {
        // Bgra8UnormSrgb viewed as itself for 3D, as plain for egui.
        assert_eq!(
            surface_view_formats(Bgra8UnormSrgb, Bgra8UnormSrgb, Bgra8Unorm),
            vec![Bgra8Unorm]
        );
    }

    #[test]
    fn a_web_surface_lists_its_srgb_form() {
        // Bgra8Unorm viewed as sRGB for 3D and as itself for egui.
        assert_eq!(
            surface_view_formats(Bgra8Unorm, Bgra8UnormSrgb, Bgra8Unorm),
            vec![Bgra8UnormSrgb]
        );
    }

    #[test]
    fn the_fallback_lists_nothing_extra_on_desktop() {
        assert_eq!(
            surface_view_formats(Bgra8UnormSrgb, Bgra8UnormSrgb, Bgra8UnormSrgb),
            vec![]
        );
    }

    #[test]
    fn a_format_with_no_srgb_form_lists_nothing() {
        assert_eq!(
            surface_view_formats(Rgba16Float, Rgba16Float, Rgba16Float),
            vec![]
        );
    }

    #[test]
    fn a_zero_width_or_height_stays_unconfigured() {
        assert_eq!(clamp_size(0, 600, 8192), None);
        assert_eq!(clamp_size(800, 0, 8192), None);
        assert_eq!(clamp_size(0, 0, 8192), None);
    }

    #[test]
    fn a_size_within_the_limit_is_kept() {
        assert_eq!(clamp_size(800, 600, 8192), Some((800, 600)));
        assert_eq!(clamp_size(8192, 1, 8192), Some((8192, 1)));
    }

    #[test]
    fn each_side_over_the_limit_is_clamped_alone() {
        assert_eq!(clamp_size(10_000, 600, 8192), Some((8192, 600)));
        assert_eq!(clamp_size(800, 10_000, 8192), Some((800, 8192)));
        assert_eq!(clamp_size(10_000, 20_000, 8192), Some((8192, 8192)));
    }

    #[test]
    fn every_status_has_its_action() {
        let table = [
            (SurfaceStatus::Success, SurfaceAction::Draw),
            (
                SurfaceStatus::Suboptimal,
                SurfaceAction::DrawThenReconfigure,
            ),
            (SurfaceStatus::Timeout, SurfaceAction::Skip),
            (SurfaceStatus::Occluded, SurfaceAction::SkipOccluded),
            (SurfaceStatus::Outdated, SurfaceAction::ReconfigureAndSkip),
            (SurfaceStatus::Lost, SurfaceAction::RecreateAndSkip),
            (SurfaceStatus::Validation, SurfaceAction::LogAndSkip),
        ];
        for (status, action) in table {
            assert_eq!(surface_action(status), action, "{status:?}");
        }
    }
}
